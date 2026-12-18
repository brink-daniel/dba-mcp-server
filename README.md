# DBA MCP Server

Use MCP clients to inspect SQL Server health, activity, backups, SQL Agent jobs, error logs, and availability groups. The server runs on Windows and uses its Windows service or process account for SQL Server Windows Integrated Authentication.

## Requirements

- Windows.
- A Windows account with the SQL Server permissions required by the tools you plan to use.
- Network access from the server process to each target SQL Server. Named instances also require access to SQL Server Browser on UDP port `1434`.
- Rust and the Windows MSVC build tools only if you are building from source. They are not needed to run a prebuilt executable.

The server supports Windows Integrated Authentication only.

## Set up a Rust development environment

1. Install the stable Rust toolchain with [rustup for Windows](https://www.rust-lang.org/tools/install). Rustup installs `rustc`, Cargo, and the `rustup` toolchain manager.
2. Use the default MSVC Rust toolchain. If prompted, install the Visual Studio C++ build tools and Windows SDK required by the MSVC linker. See the [Rustup Windows guide](https://rust-lang.github.io/rustup/installation/windows-msvc.html).
3. Open a new PowerShell window and verify the installation:

```powershell
rustc --version
cargo --version
rustup show
```

## Build the code

Open PowerShell or Command Prompt in the repository directory. The provided scripts wrap the equivalent Cargo commands:

```bat
build-dev.cmd
build-release.cmd
```

Or run Cargo directly:

```powershell
cargo build
cargo build --release
```

The development executable is `target\debug\dba-mcp-server.exe`; the optimized executable is `target\release\dba-mcp-server.exe`.

## Run as an executable

Run the executable from PowerShell. For example:

```powershell
.\target\release\dba-mcp-server.exe
```

The server listens on `0.0.0.0:8080` at `/mcp` by default and prints its endpoint and bearer token at startup. The default local endpoint is `http://localhost:8080/mcp`. Keep the token private.

### Command-line options

| Option | Default | Purpose |
| --- | --- | --- |
| `--help`, `-h` | — | Prints command-line usage and exits. |
| `--version`, `-V` | — | Prints the package name and version, then exits. |
| `--port <port>` | `8080` | HTTP listening port. |
| `--path <path>` | `/mcp` | MCP endpoint path. |
| `--dns-name <name>` | none | Adds a DNS name to the MCP server's allowed Host list and prints its endpoint. |
| `--token <token>` | generated | Sets a bearer token. It must be non-empty and contain no whitespace. If omitted, a random token is generated at startup. |
| `--max-concurrent-queries <n>` | `16` | Maximum number of SQL queries executing at once across the server and all MCP sessions. |
| `--max-concurrent-queries-per-instance <n>` | `4` | Maximum number of SQL queries executing at once for one supplied SQL Server target. Must not exceed the global limit. Targets are matched case-insensitively. |
| `--connection-timeout-secs <n>` | `15` | Maximum time for DNS or SQL Browser discovery, TCP connection, and SQL login. |
| `--query-timeout-secs <n>` | `60` | Maximum time for query execution and reading its first result set. |
| `--queue-timeout-secs <n>` | `30` | Maximum time a request waits to acquire per-instance and global query slots. |

All five values must be positive integers. Requests that cannot acquire a slot before the queue timeout return an error without connecting to SQL Server. Concurrency permits remain held through connection, query execution, and result reading, which also caps simultaneous SQL connections. Per-instance matching uses the target supplied by the caller (case-insensitively); aliases for the same server are treated as separate targets.

For example, use port `9000`, a custom path, and a DNS name:

```powershell
.\target\release\dba-mcp-server.exe --port 9000 --path /database-tools --dns-name dba.example.com
```

The endpoint would be `http://dba.example.com:9000/database-tools`. Clients must send `Authorization: Bearer <token>`; requests with a missing or incorrect token are rejected.

For a local demo, `run-demo.cmd` starts the development build with the fixed token `dba-mcp-server-demo-token`. Use it only on a trusted local network. It is not suitable for an untrusted network.

## Run as a Windows service

[WinSW](https://github.com/winsw/winsw) wraps the server executable as a Windows service. These instructions use WinSW 3.x; see the [WinSW installation guide](https://winsw.github.io/v3/) and [XML configuration reference](https://winsw.github.io/documentation/v3/docs/xml-config-file/) for other options.

### Install and configure

1. Build the release executable with `build-release.cmd`.
2. Create a service directory, for example `C:\Program Files\DBA MCP Server`, and copy `target\release\dba-mcp-server.exe` into it. Create a `logs` subdirectory for WinSW output.
3. Download the appropriate WinSW 3.x executable from [WinSW releases](https://github.com/winsw/winsw/releases). Copy it into the service directory and rename it `dba-mcp-service.exe`.
4. Create `dba-mcp-service.xml` in the same directory. Replace the token placeholder with a private token; do not commit this file to source control.

```xml
<service>
  <id>dba-mcp-server</id>
  <name>DBA MCP Server</name>
  <description>Read-only SQL Server monitoring tools over MCP.</description>
  <executable>%BASE%\dba-mcp-server.exe</executable>
  <arguments>--port 8080 --token REPLACE_WITH_PRIVATE_TOKEN --max-concurrent-queries 16 --max-concurrent-queries-per-instance 4 --connection-timeout-secs 15 --query-timeout-secs 60 --queue-timeout-secs 30</arguments>
  <workingdirectory>%BASE%</workingdirectory>
  <logpath>%BASE%\logs</logpath>
  <log mode="roll" />
</service>
```

The token must be non-empty and contain no whitespace. The server prints it at startup, and the XML stores it in plain text. Restrict access to the service directory and its `logs` subdirectory. The service listens on all network interfaces; apply the restrictions described under [Network security](#network-security).

Open PowerShell as an administrator, then install and start the service:

```powershell
Set-Location 'C:\Program Files\DBA MCP Server'
.\dba-mcp-service.exe install
.\dba-mcp-service.exe start
.\dba-mcp-service.exe status
```

WinSW writes the server's standard output and error to the configured log directory. Check those logs if the service does not start. To apply XML changes, stop and restart the service. If needed, use WinSW's `refresh` command or uninstall and install the service again.

### Change the Windows account used by the service

The Windows service account is also the identity used for SQL Server Integrated Authentication. Without an account override, the service initially runs as LocalSystem, which uses the computer account for network access. For remote SQL Server access, use a domain service account that has only the SQL Server permissions the tools need.

1. Open **Services** (`services.msc`) as an administrator.
2. Open **DBA MCP Server** properties and select the **Log On** tab.
3. Select **This account**, enter the account (for example, `DOMAIN\svc-dba-mcp`) and its current password, then apply the change. The account needs **Log on as a service** rights; domain policy may control this right.
4. Restart **DBA MCP Server** and confirm it is running. Grant this account the SQL Server permissions listed under [SQL Server permissions](#sql-server-permissions).

To rotate credentials, stop the service, update the account or password on the same **Log On** tab, apply the change, and start the service again. Windows stores the service logon credentials; do not put the SQL service account password in the WinSW XML. If you reinstall the service, configure the account again because it is stored in the Windows service configuration.

### Uninstall

Run these commands from an elevated PowerShell window in the service directory:

```powershell
.\dba-mcp-service.exe stop
.\dba-mcp-service.exe uninstall
```

After WinSW removes the service, delete the service directory if you no longer need its executable, configuration, or logs. Uninstalling the service does not delete those files.

## Tools

All tools are read-only. Successful calls return MCP tool results with `isError: false`. SQL Server and tool input validation failures return caller-visible results with `isError: true` and an error message.

Each completed tool call writes a log entry containing the tool name, supplied target instance, success or error state, elapsed time, and connecting client's peer IP address (or `client_ip=unknown` if unavailable). Error entries also include the full chained error message and are written to standard error; successful call logs go to standard output. HTTP request logs also include the peer IP. When using a proxy, this is the proxy's IP address. HTTP requests with non-success status codes are logged to standard error.

| Tool | Arguments | Description |
| --- | --- | --- |
| `get_databases` | `instance` | Lists database names, states, access, recovery model, compatibility, collation, and selected database settings. |
| `get_current_activity` | `instance` | Shows active user requests, session details, waits, blockers, resource counts, SQL statement, and batch text. |
| `get_disk_space` | `instance` | Reports total and available space for volumes containing SQL Server database files. |
| `get_database_file_usage` | `instance` | Reports allocated file size, maximum size, autogrowth, and file path. Allocated size is not used-page space. |
| `get_wait_stats` | `instance` | Reports the largest non-idle cumulative wait types since the last SQL Server restart. Interpret with uptime and workload; this tool does not reset wait statistics. |
| `get_top_queries_by_cpu` | `instance` | Lists the top 25 cached statements by total CPU, with execution counts and average resource use. Values accrue since each plan was compiled and disappear when a plan leaves cache or SQL Server restarts. |
| `get_missing_indexes` | `instance` | Lists up to 50 advisory missing-index DMV suggestions ranked by estimated impact. Suggestions may overlap existing indexes and reset on restart or other cache events. |
| `get_tempdb_usage` | `instance` | Reports tempdb free space, version store and object allocations, plus sessions with the largest cumulative session allocations. |
| `get_backup_history_by_database` | `instance`, `database` | Reads backup history from `msdb`, including backup type, start and finish, sizes, server, and media path. |
| `get_restore_history_by_database` | `instance`, `database` | Reads restore history from `msdb`, including destination, restore type, date, options, user, and source backup times. |
| `get_server_errorlog` | `instance`, optional `log_number` | Reads a SQL Server error log. `log_number` defaults to `0` (current); `1` is the previous log. |
| `get_agent_errorlog` | `instance`, optional `log_number` | Reads a SQL Server Agent error log. `log_number` defaults to `0` (current); `1` is the previous log. |
| `get_sqlagent_jobs` | `instance` | Lists SQL Server Agent jobs and basic metadata. |
| `get_sqlagent_job_history_by_job_name` | `instance`, `job_name` | Reads history for a named SQL Agent job, including step and outcome, status, duration, and message. |
| `get_sqlagent_jobs_running_between_start_end_time` | `instance`, `start_datetime`, `end_datetime` | Lists job runs that overlap a time range. Use ISO 8601 values in `YYYY-MM-DDTHH:MM:SS` form; fractional seconds are accepted. |
| `get_query_execution_aborted` | `instance`, `database`, optional `start_datetime`, optional `end_datetime` | Reads Query Store client-aborted execution aggregates from intervals overlapping the range. Defaults to the previous hour through now. Query Store does not provide individual event timestamps; aborted executions are not necessarily timeouts. |
| `get_query_execution_exception` | `instance`, `database`, optional `start_datetime`, optional `end_datetime` | Reads Query Store execution exception aggregates from intervals overlapping the range. Defaults to the previous hour through now. Query Store does not provide individual event timestamps. |
| `get_availability_group_status` | `instance` | Reports availability group replica names, availability and failover modes, role connection settings, local/remote role and health state, last connection error, log send and redo queue sizes, and each replica's read-only routing list. |

## Skill integration and connecting a client

The repository includes a Codex MCP configuration and a DBA skill that explains how to use the tools.

- **Codex:** `.codex/config.toml` registers `dba_mcp_server` at `http://localhost:8080/mcp` and reads the bearer token from the `DBA_MCP_TOKEN` Windows environment variable. Set the variable, then fully restart Codex so it loads the project MCP configuration and inherits the token.
- **Codex skill:** `.agents/skills/dba-mcp-server/SKILL.md` describes the connected tools, target selection, and their limits. Codex can use the skill when answering SQL Server administration and diagnostic questions.
- **Clients using this `mcp.json` input convention:** `mcp.json` registers `dba-mcp-server` at the default endpoint and prompts for `dba-mcp-token`. Enter the token printed by the running server when requested.

If you change the server's HTTP port or path, update the endpoint in the client configuration. Do not commit a real token to a configuration file.

## Network security

The server listens on all network interfaces by default, uses plain HTTP, and allows cross-origin requests. Bearer authentication does not encrypt traffic. Keep the listener on a trusted network, restrict access with Windows Firewall, or place it behind a trusted TLS-terminating proxy before exposing it outside a trusted local environment. Do not use the fixed demo token outside a local demo.

## Connect to SQL Server

Every tool takes an `instance` target. Use one of these forms:

- `localhost` — connect to TCP port `1433`.
- `sqlserver.example.com` — connect to TCP port `1433`.
- `sqlserver.example.com:51433` — connect directly to the specified TCP port.
- `sqlserver.example.com,51433` — connect directly to the specified TCP port.
- `sqlserver.example.com\REPORTING` — ask SQL Server Browser for the named instance's TCP port, then connect to it.

For a named instance, SQL Server Browser must be running on the SQL Server host, and UDP port `1434` must be reachable from the MCP server. A host with no explicit port defaults to `1433`; an explicit `hostname:port` or `hostname,port` does not use SQL Browser.

Targets must use exactly one of these forms. Empty targets and targets containing whitespace are rejected. Explicit ports must be numeric and between `1` and `65535`. Do not combine a named instance and a port: `sqlserver.example.com\REPORTING:51433` and `sqlserver.example.com:51433\REPORTING` are invalid. Validation runs before DNS lookup, SQL Browser discovery, or a SQL Server connection attempt.

The SQL Server certificate is trusted by the client configuration.

## SQL Server permissions

SQL Server connections use the Windows account running the server process or service. Give that account a SQL Server login, access to the databases it needs, and only the read permissions for the tools you plan to use. The server does not need `sysadmin` or `db_owner`.

- **Database and file details:** `VIEW ANY DATABASE` and `VIEW ANY DEFINITION` at the server level. Seeing offline databases may require additional permissions.
- **Activity, disk, availability groups, wait stats, query plan cache, missing-index DMVs, and tempdb usage:** `VIEW SERVER STATE` on SQL Server 2019 and earlier, or `VIEW SERVER PERFORMANCE STATE` on SQL Server 2022 and later. Availability group tools also need `VIEW ANY DEFINITION`.
- **Backups, restores, and SQL Agent:** grant `SELECT` on the relevant tables in `msdb` (`backupset`, `backupmediafamily`, `restorehistory`, `sysjobs`, `sysjobhistory`, `sysjobsteps`).
- **Error logs:** grant `EXECUTE` on `dbo.xp_readerrorlog` to a user in `master`. On SQL Server 2019 and earlier, also grant `VIEW SERVER STATE`; on SQL Server 2022 and later, grant `VIEW ANY ERROR LOG` or `VIEW SERVER PERFORMANCE STATE`.
- **Query Store execution reports:** grant `VIEW DATABASE STATE` (SQL Server 2019 and earlier) or `VIEW DATABASE PERFORMANCE STATE` (SQL Server 2022 and later) in each target database.

For example, these server-level grants enable common inventory and monitoring tools on SQL Server 2022 or later. Replace the login with the Windows account running the server:

```sql
USE [master];
GRANT VIEW ANY DATABASE TO [DOMAIN\service-account];
GRANT VIEW ANY DEFINITION TO [DOMAIN\service-account];
GRANT VIEW SERVER PERFORMANCE STATE TO [DOMAIN\service-account];
```

Use `VIEW SERVER STATE` in place of `VIEW SERVER PERFORMANCE STATE` on SQL Server 2019 and earlier. Database-level access requires a user mapped to the login in each database. Actual access also depends on SQL Server version, explicit denies, and enabled features.
