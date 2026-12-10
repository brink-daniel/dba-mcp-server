use std::net::{SocketAddr, ToSocketAddrs};

use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
#[cfg(windows)]
use tiberius::AuthMethod;
use tiberius::{Client, ColumnData, ColumnType, Config, Row, ToSql};
use tokio::{
    net::{TcpStream, UdpSocket},
    time::{Duration, timeout},
};
use tokio_util::compat::TokioAsyncWriteCompatExt;

pub(crate) async fn query_instance(
    instance: &str,
    database: Option<&str>,
    query: &str,
    params: &[&dyn ToSql],
) -> Result<String> {
    let (host, port) = resolve_instance(instance).await?;
    let mut config = Config::new();
    config.host(host);
    config.port(port);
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
    let address = config.get_addr();
    let socket_addr = address
        .to_socket_addrs()
        .with_context(|| format!("Could not resolve SQL Server instance {instance}"))?
        .next()
        .ok_or_else(|| anyhow!("Could not resolve SQL Server instance {instance}"))?;
    let tcp = TcpStream::connect(socket_addr)
        .await
        .with_context(|| format!("Could not connect to SQL Server instance {instance}"))?;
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

async fn resolve_instance(instance: &str) -> Result<(String, u16)> {
    match parse_target(instance)? {
        ParsedTarget::Host(host) => Ok((host, 1433)),
        ParsedTarget::HostPort(host, port) => Ok((host, port)),
        ParsedTarget::NamedInstance(host, name) => {
            let port = discover_instance_port(&host, &name).await?;
            Ok((host, port))
        }
    }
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
    if target.contains(':') {
        let (host, port) = target
            .rsplit_once(':')
            .ok_or_else(|| anyhow!("Invalid SQL Server target {target}"))?;
        if host.is_empty() || host.contains(':') || port.is_empty() {
            return Err(anyhow!("Invalid SQL Server host and port {target}"));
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

async fn discover_instance_port(host: &str, instance: &str) -> Result<u16> {
    let browser_addr = format!("{host}:1434")
        .to_socket_addrs()
        .with_context(|| format!("Could not resolve SQL Server host {host}"))?
        .next()
        .ok_or_else(|| anyhow!("Could not resolve SQL Server host {host}"))?;
    let bind_addr = match browser_addr {
        SocketAddr::V4(_) => "0.0.0.0:0",
        SocketAddr::V6(_) => "[::]:0",
    };
    let socket = UdpSocket::bind(bind_addr)
        .await
        .context("Could not open SQL Browser UDP socket")?;
    let mut request = vec![0x04];
    request.extend_from_slice(instance.as_bytes());
    request.push(0);
    socket
        .send_to(&request, browser_addr)
        .await
        .with_context(|| format!("Could not query SQL Browser on {host}:1434"))?;
    let mut response = [0u8; 4096];
    let (length, _) = timeout(Duration::from_secs(3), socket.recv_from(&mut response))
        .await
        .map_err(|_| anyhow!("Timed out querying SQL Browser for {host}\\{instance}"))?
        .with_context(|| format!("Could not receive SQL Browser response from {host}"))?;
    parse_browser_response(&response[..length], instance).with_context(|| {
        format!("Could not discover TCP port for SQL Server instance {host}\\{instance}")
    })
}

fn parse_browser_response(response: &[u8], requested_instance: &str) -> Result<u16> {
    if response.len() < 3 || response[0] != 0x05 {
        return Err(anyhow!("Invalid SQL Browser response"));
    }
    let payload_len = u16::from_le_bytes([response[1], response[2]]) as usize;
    if payload_len > response.len() - 3 {
        return Err(anyhow!("Truncated SQL Browser response"));
    }
    let payload = std::str::from_utf8(&response[3..3 + payload_len])?;
    for record in payload.split(";;").filter(|record| !record.is_empty()) {
        let fields: Vec<_> = record.split(';').collect();
        let mut name = None;
        let mut tcp = None;
        for pair in fields.chunks_exact(2) {
            match pair[0] {
                "InstanceName" => name = Some(pair[1]),
                "tcp" => tcp = Some(pair[1]),
                _ => {}
            }
        }
        if name.is_some_and(|name| name.eq_ignore_ascii_case(requested_instance)) {
            return tcp
                .ok_or_else(|| anyhow!("SQL Browser response has no TCP port"))?
                .parse::<u16>()
                .map_err(Into::into);
        }
    }
    Err(anyhow!("SQL Browser did not return the requested instance"))
}

#[cfg(test)]
mod tests {
    use super::{ParsedTarget, parse_browser_response, parse_target, resolve_instance};

    fn browser_packet(payload: &str) -> Vec<u8> {
        let mut packet = vec![0x05];
        packet.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        packet.extend_from_slice(payload.as_bytes());
        packet
    }

    #[test]
    fn parses_matching_instance_tcp_port_case_insensitively() {
        let packet = browser_packet(
            "ServerName;db1;InstanceName;REPORTS;IsClustered;No;Version;16.0;tcp;51433;np;\\\\db1\\pipe\\MSSQL$REPORTS\\sql\\query;;",
        );
        assert_eq!(parse_browser_response(&packet, "reports").unwrap(), 51433);
    }

    #[test]
    fn rejects_missing_or_invalid_browser_records() {
        assert!(
            parse_browser_response(&browser_packet("InstanceName;OTHER;tcp;51433;;"), "reports")
                .is_err()
        );
        assert!(parse_browser_response(&[0x05, 0xff, 0xff], "reports").is_err());
    }

    #[tokio::test]
    async fn retains_host_and_explicit_port_parsing() {
        assert_eq!(
            resolve_instance("sql.example.com").await.unwrap(),
            ("sql.example.com".into(), 1433)
        );
        assert_eq!(
            resolve_instance("sql.example.com:51433").await.unwrap(),
            ("sql.example.com".into(), 51433)
        );
    }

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
            parse_target("sql.example.com\\REPORTS"),
            Ok(ParsedTarget::NamedInstance(_, _))
        ));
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
            "sql.example.com:65536",
            "sql.example.com:0",
            "sql.example.com:1433:51433",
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
