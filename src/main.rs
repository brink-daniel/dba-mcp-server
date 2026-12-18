use std::{net::SocketAddr, sync::Arc, time::Instant};

use anyhow::{Context, Result, bail, ensure};
use axum::{
    Router,
    extract::{ConnectInfo, Request, State},
    http::{StatusCode, header::AUTHORIZATION},
    middleware::{Next, from_fn_with_state},
    response::{IntoResponse, Response},
};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use tower_http::cors::{Any, CorsLayer};

async fn require_bearer_token(
    State(token): State<Arc<str>>,
    request: Request,
    next: Next,
) -> Response {
    let expected = format!("Bearer {token}");
    let provided = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok());

    if provided == Some(expected.as_str()) {
        next.run(request).await
    } else {
        (StatusCode::UNAUTHORIZED, [("www-authenticate", "Bearer")]).into_response()
    }
}

async fn log_requests(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let client_ip = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip().to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let mut request = request;
    request
        .extensions_mut()
        .insert(tools::ClientIp(client_ip.clone()));
    let started = Instant::now();

    println!(
        "[{}] --> {method} {path} client_ip={client_ip}",
        chrono::Utc::now().to_rfc3339()
    );
    let response = next.run(request).await;
    let log_entry = format!(
        "[{}] <-- {method} {path} {} ({:?}) client_ip={client_ip}",
        chrono::Utc::now().to_rfc3339(),
        response.status(),
        started.elapsed()
    );
    if response.status().is_success() {
        println!("{log_entry}");
    } else {
        eprintln!("{log_entry}");
    }
    response
}

mod tools;

use tools::SqlServerTools;

mod db;
pub(crate) use db::query_instance;

// Named command-line parameters: --help, --version, --port <port>,
// --path <path>, --dns-name <name>, --token <token>, and query concurrency and
// timeout limits. If token is omitted, a cryptographically random token is generated.
// Examples:
//   cargo run
//   cargo run -- --port 9000 --path /database-tools --dns-name dba.example.com
//   cargo run -- --token my-predefined-token
#[tokio::main]
async fn main() -> Result<()> {
    let options = parse_args()?;
    db::configure_limits(db::QueryLimits {
        max_concurrent_queries: options.max_concurrent_queries,
        max_concurrent_queries_per_instance: options.max_concurrent_queries_per_instance,
        connection_timeout_secs: options.connection_timeout_secs,
        query_timeout_secs: options.query_timeout_secs,
        queue_timeout_secs: options.queue_timeout_secs,
    })?;
    let port = options.port;
    let path = options.path;
    let dns_name = options.dns_name;
    let token_arg = options.token;
    let token = match token_arg {
        Some(token) => token,
        None => generate_token()?,
    };
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let server_name = std::env::var("COMPUTERNAME")
        .ok()
        .filter(|name| !name.trim().is_empty());
    let mut allowed_hosts = vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        "::1".to_string(),
    ];
    if let Some(name) = &server_name {
        allowed_hosts.push(name.clone());
    }
    if let Some(name) = &dns_name {
        allowed_hosts.push(name.clone());
    }

    let service = StreamableHttpService::new(
        || Ok(SqlServerTools::new()),
        LocalSessionManager::default().into(),
        StreamableHttpServerConfig::default().with_allowed_hosts(allowed_hosts),
    );

    let app = Router::new()
        .nest_service(&path, service)
        .layer(from_fn_with_state(
            Arc::<str>::from(token.as_str()),
            require_bearer_token,
        ))
        .layer(axum::middleware::from_fn(log_requests))
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_headers(Any)
                .allow_methods(Any),
        );

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("Could not bind MCP server to {addr}"))?;
    println!("Streamable HTTP MCP server listening on {addr}");
    println!("MCP endpoint: http://localhost:{port}{path}");
    if let Some(name) = server_name {
        println!("MCP endpoint: http://{name}:{port}{path}");
    }
    if let Some(name) = dns_name {
        println!("MCP endpoint: http://{name}:{port}{path}");
    }
    println!("Authorization: Bearer {token}");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

struct CliOptions {
    port: u16,
    path: String,
    dns_name: Option<String>,
    token: Option<String>,
    max_concurrent_queries: usize,
    max_concurrent_queries_per_instance: usize,
    connection_timeout_secs: u64,
    query_timeout_secs: u64,
    queue_timeout_secs: u64,
}

fn parse_args() -> Result<CliOptions> {
    let mut options = CliOptions {
        port: 8080,
        path: "/mcp".to_string(),
        dns_name: None,
        token: None,
        max_concurrent_queries: 16,
        max_concurrent_queries_per_instance: 4,
        connection_timeout_secs: 15,
        query_timeout_secs: 60,
        queue_timeout_secs: 30,
    };
    let mut args = std::env::args().skip(1);

    while let Some(option) = args.next() {
        let value = || anyhow::anyhow!("Missing value for {option}");
        match option.as_str() {
            "--port" => {
                options.port = args
                    .next()
                    .ok_or_else(value)?
                    .parse::<u16>()
                    .context("Port must be a number between 0 and 65535")?;
            }
            "--path" => options.path = args.next().ok_or_else(value)?,
            "--dns-name" => options.dns_name = Some(args.next().ok_or_else(value)?),
            "--token" => options.token = Some(args.next().ok_or_else(value)?),
            "--max-concurrent-queries" => {
                options.max_concurrent_queries =
                    parse_positive_usize(&args.next().ok_or_else(value)?, &option)?
            }
            "--max-concurrent-queries-per-instance" => {
                options.max_concurrent_queries_per_instance =
                    parse_positive_usize(&args.next().ok_or_else(value)?, &option)?
            }
            "--connection-timeout-secs" => {
                options.connection_timeout_secs =
                    parse_positive(&args.next().ok_or_else(value)?, &option)?
            }
            "--query-timeout-secs" => {
                options.query_timeout_secs =
                    parse_positive(&args.next().ok_or_else(value)?, &option)?
            }
            "--queue-timeout-secs" => {
                options.queue_timeout_secs =
                    parse_positive(&args.next().ok_or_else(value)?, &option)?
            }
            "--help" | "-h" => {
                println!("dba-mcp-server {}", env!("CARGO_PKG_VERSION"));
                println!("Usage: dba-mcp-server [OPTIONS]\n");
                println!("Options:");
                println!("  -h, --help              Print help information");
                println!("  -V, --version           Print version information");
                println!("      --port <port>       HTTP port (default: 8080)");
                println!("      --path <path>       MCP endpoint path (default: /mcp)");
                println!("      --dns-name <name>   Add a DNS name to the allowed Host list");
                println!("      --token <token>     Set bearer token (generated if omitted)");
                println!(
                    "      --max-concurrent-queries <n>                  Global active query limit (default: 16)"
                );
                println!(
                    "      --max-concurrent-queries-per-instance <n>     Per-instance active query limit (default: 4)"
                );
                println!(
                    "      --connection-timeout-secs <n>                  Connection timeout (default: 15)"
                );
                println!(
                    "      --query-timeout-secs <n>                       Query execution/read timeout (default: 60)"
                );
                println!(
                    "      --queue-timeout-secs <n>                       Maximum time waiting for a query slot (default: 30)"
                );
                println!(
                    "\nExample: dba-mcp-server --port 9000 --path /database-tools --dns-name dba.example.com"
                );
                std::process::exit(0);
            }
            "--version" | "-V" => {
                println!("dba-mcp-server {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            _ => bail!("Unknown command-line option: {option}. Use --help for usage."),
        }
    }

    if let Some(name) = &options.dns_name {
        ensure!(!name.trim().is_empty(), "DNS name must not be empty");
    }
    if let Some(token) = &options.token {
        ensure!(
            !token.is_empty() && !token.chars().any(char::is_whitespace),
            "Token must be non-empty and contain no whitespace"
        );
    }
    ensure!(
        options.max_concurrent_queries_per_instance <= options.max_concurrent_queries,
        "--max-concurrent-queries-per-instance must be less than or equal to --max-concurrent-queries"
    );

    Ok(options)
}

fn parse_positive(value: &str, option: &str) -> Result<u64> {
    let parsed = value
        .parse::<u64>()
        .with_context(|| format!("{option} must be a positive integer"))?;
    ensure!(parsed > 0, "{option} must be greater than zero");
    Ok(parsed)
}

fn parse_positive_usize(value: &str, option: &str) -> Result<usize> {
    let parsed = value
        .parse::<usize>()
        .with_context(|| format!("{option} must be a positive integer"))?;
    ensure!(parsed > 0, "{option} must be greater than zero");
    Ok(parsed)
}

fn generate_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).context("Could not generate a secure bearer token")?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}
