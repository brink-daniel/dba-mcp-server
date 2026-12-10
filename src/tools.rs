mod admin;
mod dmv;
mod querystore;
mod sqlagent;

use std::{future::Future, time::Instant};

use anyhow::Result;
use rmcp::{
    ServerHandler,
    handler::server::router::tool::ToolRouter,
    model::{CallToolResult, ContentBlock},
    tool_handler,
};

pub(super) async fn log_tool_call<F>(
    name: &'static str,
    instance: &str,
    operation: F,
) -> CallToolResult
where
    F: Future<Output = Result<String>>,
{
    let started = Instant::now();
    let outcome = operation.await;
    let elapsed = started.elapsed();
    let (state, result, error_message) = match outcome {
        Ok(value) => (
            "success",
            CallToolResult::success(vec![ContentBlock::text(value)]),
            None,
        ),
        Err(error) => {
            let full_error = format!("{error:#}");
            (
                "error",
                CallToolResult::error(vec![ContentBlock::text(full_error.clone())]),
                Some(full_error),
            )
        }
    };
    let log_entry = format!(
        "[{}] MCP tool {name} target={instance:?} state={state} elapsed={elapsed:?}{}",
        chrono::Utc::now().to_rfc3339(),
        error_message
            .as_deref()
            .map(|message| format!(" error={message}"))
            .unwrap_or_default()
    );
    if error_message.is_some() {
        eprintln!("{log_entry}");
    } else {
        println!("{log_entry}");
    }
    result
}

#[derive(Clone)]
pub(crate) struct SqlServerTools {
    tool_router: ToolRouter<Self>,
}

impl SqlServerTools {
    pub(crate) fn new() -> Self {
        Self {
            tool_router: SqlServerTools::query_store_router()
                + SqlServerTools::activity_router()
                + SqlServerTools::jobs_router()
                + SqlServerTools::admin_router(),
        }
    }
}

#[tool_handler(
    router = self.tool_router,
    instructions = "This server provides strictly read-only access to records. Do not attempt modification workflows."
)]
impl ServerHandler for SqlServerTools {}

#[cfg(test)]
mod tests {
    use super::log_tool_call;

    #[tokio::test]
    async fn successful_tool_result_is_not_an_error() {
        let result = log_tool_call("test_success", "sql.example.com", async {
            Ok("[]".to_owned())
        })
        .await;
        assert_eq!(result.is_error, Some(false));
        assert_eq!(result.content.len(), 1);
    }

    #[tokio::test]
    async fn failed_tool_result_sets_error_flag_and_message() {
        let result = log_tool_call("test_failure", "sql.example.com\\REPORTS", async {
            Err(anyhow::anyhow!("Invalid SQL Server target"))
        })
        .await;
        assert_eq!(result.is_error, Some(true));
        assert!(format!("{:?}", result.content).contains("Invalid SQL Server target"));
    }
}
