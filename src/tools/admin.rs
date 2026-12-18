use rmcp::service::{RequestContext, RoleServer};
use rmcp::{
    handler::server::wrapper::Parameters, model::CallToolResult, schemars, tool, tool_router,
};
use serde::Deserialize;
use tiberius::ToSql;

use super::{SqlServerTools, log_tool_call};
use crate::query_instance;

const BACKUP_HISTORY_QUERY: &str = include_str!("../../queries/backup_history_by_database.sql");
const RESTORE_HISTORY_QUERY: &str = include_str!("../../queries/restore_history_by_database.sql");
const SERVER_ERRORLOG_QUERY: &str = include_str!("../../queries/server_errorlog.sql");
const AGENT_ERRORLOG_QUERY: &str = include_str!("../../queries/agent_errorlog.sql");
const AVAILABILITY_GROUP_STATUS_QUERY: &str =
    include_str!("../../queries/availability_group_status.sql");

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct BackupHistoryArgs {
    /// SQL Server target: host, host:port or host,port, or host\instance.
    instance: String,
    /// Database whose history should be retrieved.
    database: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ErrorLogArgs {
    /// SQL Server target: host, host:port or host,port, or host\instance.
    instance: String,
    /// Error log number: 0 is current, 1 is previous, and so on. Defaults to 0.
    log_number: Option<i32>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct AvailabilityGroupStatusArgs {
    /// SQL Server target: host, host:port or host,port, or host\instance.
    instance: String,
}

#[tool_router(router = admin_router, vis = "pub(super)")]
impl SqlServerTools {
    #[tool(
        name = "get_backup_history_by_database",
        description = "Retrieves backup history for a database on a SQL Server instance",
        annotations(read_only_hint = true, idempotent_hint = true)
    )]
    async fn get_backup_history_by_database(
        &self,
        context: RequestContext<RoleServer>,
        Parameters(args): Parameters<BackupHistoryArgs>,
    ) -> CallToolResult {
        log_tool_call(
            "get_backup_history_by_database",
            &args.instance,
            Some(&context),
            async {
                let params: [&dyn ToSql; 1] = [&args.database];
                query_instance(
                    &args.instance,
                    Some("msdb"),
                    BACKUP_HISTORY_QUERY.trim(),
                    &params,
                )
                .await
                .map_err(|error| anyhow::anyhow!("SQL Server error: {error:#}"))
            },
        )
        .await
    }

    #[tool(
        name = "get_restore_history_by_database",
        description = "Retrieves restore history for a database on a SQL Server instance",
        annotations(read_only_hint = true, idempotent_hint = true)
    )]
    async fn get_restore_history_by_database(
        &self,
        context: RequestContext<RoleServer>,
        Parameters(args): Parameters<BackupHistoryArgs>,
    ) -> CallToolResult {
        log_tool_call(
            "get_restore_history_by_database",
            &args.instance,
            Some(&context),
            async {
                let params: [&dyn ToSql; 1] = [&args.database];
                query_instance(
                    &args.instance,
                    Some("msdb"),
                    RESTORE_HISTORY_QUERY.trim(),
                    &params,
                )
                .await
                .map_err(|error| anyhow::anyhow!("SQL Server error: {error:#}"))
            },
        )
        .await
    }

    #[tool(
        name = "get_server_errorlog",
        description = "Reads entries from the SQL Server error log",
        annotations(read_only_hint = true, idempotent_hint = true)
    )]
    async fn get_server_errorlog(
        &self,
        context: RequestContext<RoleServer>,
        Parameters(args): Parameters<ErrorLogArgs>,
    ) -> CallToolResult {
        log_tool_call(
            "get_server_errorlog",
            &args.instance,
            Some(&context),
            read_error_log(
                &args.instance,
                args.log_number.unwrap_or(0),
                SERVER_ERRORLOG_QUERY,
            ),
        )
        .await
    }

    #[tool(
        name = "get_agent_errorlog",
        description = "Reads entries from the SQL Server Agent error log",
        annotations(read_only_hint = true, idempotent_hint = true)
    )]
    async fn get_agent_errorlog(
        &self,
        context: RequestContext<RoleServer>,
        Parameters(args): Parameters<ErrorLogArgs>,
    ) -> CallToolResult {
        log_tool_call(
            "get_agent_errorlog",
            &args.instance,
            Some(&context),
            read_error_log(
                &args.instance,
                args.log_number.unwrap_or(0),
                AGENT_ERRORLOG_QUERY,
            ),
        )
        .await
    }

    #[tool(
        name = "get_availability_group_status",
        description = "Retrieves availability group replica settings and status, including availability and failover modes, role connection settings, role and health state, last connection error, log send and redo queue sizes, and read-only routing lists",
        annotations(read_only_hint = true, idempotent_hint = true)
    )]
    async fn get_availability_group_status(
        &self,
        context: RequestContext<RoleServer>,
        Parameters(args): Parameters<AvailabilityGroupStatusArgs>,
    ) -> CallToolResult {
        log_tool_call(
            "get_availability_group_status",
            &args.instance,
            Some(&context),
            async {
                query_instance(
                    &args.instance,
                    None,
                    AVAILABILITY_GROUP_STATUS_QUERY.trim(),
                    &[],
                )
                .await
                .map_err(|error| anyhow::anyhow!("SQL Server error: {error:#}"))
            },
        )
        .await
    }
}

async fn read_error_log(instance: &str, log_number: i32, query: &str) -> anyhow::Result<String> {
    if log_number < 0 {
        return Err(anyhow::anyhow!(
            "Invalid log_number: it must be zero or greater"
        ));
    }
    let params: [&dyn ToSql; 1] = [&log_number];
    query_instance(instance, None, query.trim(), &params)
        .await
        .map_err(|error| anyhow::anyhow!("SQL Server error: {error:#}"))
}
