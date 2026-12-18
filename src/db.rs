use std::net::ToSocketAddrs;

use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
#[cfg(windows)]
use tiberius::AuthMethod;
use tiberius::{Client, ColumnData, ColumnType, Config, Row, SqlBrowser, ToSql};
use tokio::net::TcpStream;
use tokio_util::compat::TokioAsyncWriteCompatExt;

pub(crate) async fn query_instance(
    instance: &str,
    database: Option<&str>,
    query: &str,
    params: &[&dyn ToSql],
) -> Result<String> {
    let target = parse_target(instance)?;
    let mut config = Config::new();
    let uses_sql_browser = match &target {
        ParsedTarget::Host(host) => {
            config.host(host);
            config.port(1433);
            false
        }
        ParsedTarget::HostPort(host, port) => {
            config.host(host);
            config.port(*port);
            false
        }
        ParsedTarget::NamedInstance(host, name) => {
            config.host(host);
            config.instance_name(name);
            true
        }
    };
    if let Some(database) = database {
        config.database(database);
    }
    #[cfg(windows)]
    config.authentication(AuthMethod::Integrated);
    #[cfg(not(windows))]
    return Err(anyhow!(
        "Windows authentication is only available when running on Windows"
    ));
    config.trust_cert();
    let tcp = if uses_sql_browser {
        TcpStream::connect_named(&config).await.with_context(|| {
            format!("Could not discover or connect to SQL Server instance {instance}")
        })?
    } else {
        let address = config.get_addr();
        let socket_addr = address
            .to_socket_addrs()
            .with_context(|| format!("Could not resolve SQL Server instance {instance}"))?
            .next()
            .ok_or_else(|| anyhow!("Could not resolve SQL Server instance {instance}"))?;
        TcpStream::connect(socket_addr)
            .await
            .with_context(|| format!("Could not connect to SQL Server instance {instance}"))?
    };
    tcp.set_nodelay(true)?;
    let mut client = Client::connect(config, tcp.compat_write())
        .await
        .with_context(|| format!("SQL Server login failed for instance {instance}"))?;

    let rows = client
        .query(query, params)
        .await
        .context("SQL Server query failed")?
        .into_first_result()
        .await
        .context("Could not read SQL Server query results")?;

    let results: Vec<Value> = rows
        .iter()
        .map(|row| {
            let mut result = serde_json::Map::new();
            for (index, (column, value)) in row.cells().enumerate() {
                result.insert(
                    column.name().to_owned(),
                    column_data_to_json(row, index, column.column_type(), value),
                );
            }
            Value::Object(result)
        })
        .collect();
    Ok(serde_json::to_string(&results)?)
}

enum ParsedTarget {
    Host(String),
    HostPort(String, u16),
    NamedInstance(String, String),
}

fn parse_target(target: &str) -> Result<ParsedTarget> {
    if target.is_empty() || target.trim() != target || target.chars().any(char::is_whitespace) {
        return Err(anyhow!(
            "SQL Server target must be non-empty and contain no whitespace"
        ));
    }
    if let Some((host, name)) = target.split_once('\\') {
        if host.is_empty() || name.is_empty() || name.contains(['\\', ':']) || host.contains(':') {
            return Err(anyhow!(
                "Invalid SQL Server target {target}; named instances use host\\instance without a port"
            ));
        }
        return Ok(ParsedTarget::NamedInstance(
            host.to_owned(),
            name.to_owned(),
        ));
    }
    if target.contains('\\') {
        return Err(anyhow!("Invalid SQL Server target {target}"));
    }
    if target.contains([':', ',']) {
        let separator = if target.contains(':') { ':' } else { ',' };
        let (host, port) = target
            .rsplit_once(separator)
            .ok_or_else(|| anyhow!("Invalid SQL Server target {target}"))?;
        if host.is_empty() || host.contains([':', ',']) || port.is_empty() {
            return Err(anyhow!("Invalid SQL Server host and port {target}"));
        }
        if !port.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(anyhow!("Invalid SQL Server TCP port in target {target}"));
        }
        let port = port
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| anyhow!("Invalid SQL Server TCP port in target {target}"))?;
        return Ok(ParsedTarget::HostPort(host.to_owned(), port));
    }
    Ok(ParsedTarget::Host(target.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::{Config, ParsedTarget, parse_target};

    #[test]
    fn accepts_supported_target_forms() {
        assert!(matches!(
            parse_target("sql.example.com"),
            Ok(ParsedTarget::Host(_))
        ));
        assert!(matches!(
            parse_target("sql.example.com:51433"),
            Ok(ParsedTarget::HostPort(_, 51433))
        ));
        assert!(matches!(
            parse_target("sql.example.com,51433"),
            Ok(ParsedTarget::HostPort(_, 51433))
        ));
        assert!(matches!(
            parse_target("sql.example.com\\REPORTS"),
            Ok(ParsedTarget::NamedInstance(_, _))
        ));
    }

    #[test]
    fn named_instances_use_tiberius_implicit_sql_browser_port() {
        let mut config = Config::new();
        config.host("sql.example.com");
        config.instance_name("REPORTS");

        assert_eq!(config.get_addr(), "sql.example.com:1434");
    }

    #[test]
    fn rejects_empty_whitespace_invalid_ports_and_mixed_instance_targets() {
        for invalid in [
            "",
            " ",
            " sql.example.com",
            "sql.example.com ",
            "sql server",
            ":1433",
            "sql.example.com:",
            "sql.example.com:abc",
            "sql.example.com:５１４３３",
            "sql.example.com:١٤٣٣",
            "sql.example.com:65536",
            "sql.example.com:0",
            "sql.example.com:1433:51433",
            "sql.example.com,1433,51433",
            "sql.example.com:1433,51433",
            "sql.example.com,1433:51433",
            "sql.example.com\\",
            "\\REPORTS",
            "sql.example.com\\REPORTS:51433",
            "sql.example.com:51433\\REPORTS",
            "sql.example.com\\REPORTS\\OTHER",
        ] {
            assert!(
                parse_target(invalid).is_err(),
                "accepted invalid target {invalid:?}"
            );
        }
    }
}

fn column_data_to_json(
    row: &Row,
    index: usize,
    column_type: ColumnType,
    value: &ColumnData<'_>,
) -> Value {
    match column_type {
        ColumnType::Datetime
        | ColumnType::Datetime4
        | ColumnType::Datetimen
        | ColumnType::Datetime2 => {
            return json!(
                row.try_get::<chrono::NaiveDateTime, _>(index)
                    .ok()
                    .flatten()
                    .map(|value| value.format("%Y-%m-%d %H:%M").to_string())
            );
        }
        ColumnType::DatetimeOffsetn => {
            return json!(
                row.try_get::<chrono::DateTime<chrono::FixedOffset>, _>(index)
                    .ok()
                    .flatten()
                    .map(|value| value.format("%Y-%m-%d %H:%M").to_string())
            );
        }
        _ => {}
    }

    match value {
        ColumnData::U8(value) => json!(value),
        ColumnData::I16(value) => json!(value),
        ColumnData::I32(value) => json!(value),
        ColumnData::I64(value) => json!(value),
        ColumnData::F32(value) => json!(value),
        ColumnData::F64(value) => json!(value),
        ColumnData::Bit(value) => json!(value),
        ColumnData::String(value) => json!(value.as_deref()),
        ColumnData::Guid(value) => json!(value.map(|value| value.to_string())),
        ColumnData::Binary(value) => json!(value.as_ref().map(|bytes| {
            bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        })),
        ColumnData::Numeric(value) => json!(value.as_ref().map(|value| format!("{value:?}"))),
        ColumnData::Xml(value) => json!(value.as_ref().map(|value| format!("{value:?}"))),
        ColumnData::DateTime(value) => json!(value.map(|value| format!("{value:?}"))),
        ColumnData::SmallDateTime(value) => json!(value.map(|value| format!("{value:?}"))),
        ColumnData::Time(value) => json!(value.map(|value| format!("{value:?}"))),
        ColumnData::Date(value) => json!(value.map(|value| format!("{value:?}"))),
        ColumnData::DateTime2(value) => json!(value.map(|value| format!("{value:?}"))),
        ColumnData::DateTimeOffset(value) => json!(value.map(|value| format!("{value:?}"))),
    }
}
