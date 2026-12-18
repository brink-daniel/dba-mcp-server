use chrono::NaiveDateTime;
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{
    handler::server::wrapper::Parameters, model::CallToolResult, schemars, tool, tool_router,
};
use serde::Deserialize;
use tiberius::ToSql;

use super::{SqlServerTools, log_tool_call};
use crate::query_instance;

const JOBS_BY_INSTANCE_QUERY: &str = include_str!("../../queries/jobs_by_instance.sql");
const JOB_HISTORY_QUERY: &str = include_str!("../../queries/job_history_by_job_name.sql");
const JOBS_RUNNING_QUERY: &str =
    include_str!("../../queries/jobs_running_between_start_end_time.sql");

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct InstanceArgs {
    /// SQL Server target: host, host:port or host,port, or host\instance.
    instance: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct JobHistoryArgs {
    /// SQL Server target: host, host:port or host,port, or host\instance.
    instance: String,
    /// SQL Server Agent job name.
    job_name: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct JobsRunningBetweenArgs {
    /// SQL Server target: host, host:port or host,port, or host\instance.
    instance: String,
    /// Start time in ISO 8601 format.
    start_datetime: String,
    /// End time in ISO 8601 format.
    end_datetime: String,
}

#[tool_router(router = jobs_router, vis = "pub(super)")]
#[allow(non_snake_case)]
impl SqlServerTools {
    #[tool(
        name = "get_sqlagent_jobs",
        description = "Lists SQL Server Agent jobs on a SQL Server instance",
        annotations(read_only_hint = true, idempotent_hint = true)
    )]
    async fn get_sqlagent_jobs(
        &self,
        context: RequestContext<RoleServer>,
        Parameters(args): Parameters<InstanceArgs>,
    ) -> CallToolResult {
        log_tool_call("get_sqlagent_jobs", &args.instance, Some(&context), async {
            query_instance(
                &args.instance,
                Some("msdb"),
                JOBS_BY_INSTANCE_QUERY.trim(),
                &[],
            )
            .await
            .map_err(|error| anyhow::anyhow!("SQL Server error: {error:#}"))
        })
        .await
    }

    #[tool(
        name = "get_sqlagent_job_history_by_job_name",
        description = "Retrieves execution history for a SQL Server Agent job by name",
        annotations(read_only_hint = true, idempotent_hint = true)
    )]
    async fn get_sqlagent_job_history_by_job_name(
        &self,
        context: RequestContext<RoleServer>,
        Parameters(args): Parameters<JobHistoryArgs>,
    ) -> CallToolResult {
        log_tool_call(
            "get_sqlagent_job_history_by_job_name",
            &args.instance,
            Some(&context),
            async {
                let params: [&dyn ToSql; 1] = [&args.job_name];
                query_instance(
                    &args.instance,
                    Some("msdb"),
                    JOB_HISTORY_QUERY.trim(),
                    &params,
                )
                .await
                .map_err(|error| anyhow::anyhow!("SQL Server error: {error:#}"))
            },
        )
        .await
    }

    #[tool(
        name = "get_sqlagent_jobs_running_between_start_end_time",
        description = "Lists SQL Server Agent job executions that overlapped a time range",
        annotations(read_only_hint = true, idempotent_hint = true)
    )]
    async fn get_sqlagent_jobs_running_between_start_end_time(
        &self,
        context: RequestContext<RoleServer>,
        Parameters(args): Parameters<JobsRunningBetweenArgs>,
    ) -> CallToolResult {
        log_tool_call(
            "get_sqlagent_jobs_running_between_start_end_time",
            &args.instance,
            Some(&context),
            async {
                let parse =
                    |value: &str| NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f");
                let start = match parse(&args.start_datetime) {
                    Ok(value) => value,
                    Err(error) => return Err(anyhow::anyhow!("Invalid start_datetime: {error}")),
                };
                let end = match parse(&args.end_datetime) {
                    Ok(value) => value,
                    Err(error) => return Err(anyhow::anyhow!("Invalid end_datetime: {error}")),
                };
                if start > end {
                    return Err(anyhow::anyhow!(
                        "Invalid time range: start_datetime must be before or equal to end_datetime"
                    ));
                }
                let params: [&dyn ToSql; 2] = [&start, &end];
                query_instance(
                    &args.instance,
                    Some("msdb"),
                    JOBS_RUNNING_QUERY.trim(),
                    &params,
                )
                .await
                .map_err(|error| anyhow::anyhow!("SQL Server error: {error:#}"))
            },
        )
        .await
    }
}
