use std::sync::Arc;

use serde_json::Value;

use zihuan_core::agent::tools::Tool;
use zihuan_core::data_refs::RelationalDbConnection;
use zihuan_core::error::{Error, Result};
use zihuan_core::model_inference::llm::tooling::FunctionTool;
use zihuan_core::storage::message::history::{
    format_history_messages_for_viewer, load_group_history_records, load_user_history,
};
use zihuan_core::utils::json_utils::optional_string_argument;

use super::common::{sanitize_positive_limit, StaticFunctionToolSpec, ToolNotificationTarget};

const DEFAULT_HISTORY_TOOL_LIMIT: i64 = 10;
const MAX_HISTORY_TOOL_LIMIT: i64 = 50;

pub(crate) struct GetRecentGroupMessagesTool {
    rdb_pool: Option<RelationalDbConnection>,
    notification_target: ToolNotificationTarget,
    self_id: Option<String>,
}

impl GetRecentGroupMessagesTool {
    pub(crate) fn new(
        rdb_pool: Option<RelationalDbConnection>,
        notification_target: ToolNotificationTarget,
        self_id: Option<String>,
    ) -> Self {
        Self { rdb_pool, notification_target, self_id }
    }
}

impl Tool for GetRecentGroupMessagesTool {
    fn spec(&self) -> Arc<dyn FunctionTool> {
        let dashboard_mode = self.notification_target.target_id().is_empty();
        let mut properties = serde_json::json!({
            "limit": { "type": "integer", "description": "要查看的消息数量，默认 10，最大 50" }
        });
        if dashboard_mode {
            properties.as_object_mut().unwrap().insert(
                "group_id".to_string(),
                serde_json::json!({ "type": "string", "description": "要查询的群号" }),
            );
        }
        let mut schema = serde_json::json!({
            "type": "object",
            "properties": properties
        });
        if dashboard_mode {
            schema
                .as_object_mut()
                .unwrap()
                .insert("required".to_string(), serde_json::json!(["group_id"]));
        } else {
            schema
                .as_object_mut()
                .unwrap()
                .insert("additionalProperties".to_string(), serde_json::json!(false));
        }
        Arc::new(StaticFunctionToolSpec {
            name: "get_recent_group_messages",
            description:
                "获取指定群或当前群的最近消息，用于快速了解最新上下文。仅在当前用户message意图不明确，分不清头绪的时候使用。",
            parameters: schema,
        })
    }
    fn execute(&self, _call_content: &str, arguments: &Value) -> Result<String> {
        let result = (|| -> Result<Value> {
            let group_id = if self.notification_target.target_id().is_empty() {
                optional_string_argument(arguments, "group_id")
                    .ok_or_else(|| Error::ValidationError("group_id is required".to_string()))?
            } else {
                if !self.notification_target.is_group() {
                    return Err(Error::ValidationError(
                        "get_recent_group_messages can only be used in group chat".to_string(),
                    ));
                }
                self.notification_target.target_id().to_string()
            };
            let rdb_pool = self.rdb_pool.as_ref().ok_or_else(|| {
                Error::ValidationError("rdb_pool is required for message lookup".to_string())
            })?;
            let limit = sanitize_positive_limit(
                arguments.get("limit").and_then(Value::as_i64),
                DEFAULT_HISTORY_TOOL_LIMIT,
                MAX_HISTORY_TOOL_LIMIT,
            );
            let RelationalDbConnection::MySql(mysql) = rdb_pool else {
                return Err(Error::ValidationError(
                    "rdb_pool must be a MySQL connection".to_string(),
                ));
            };
            let records = load_group_history_records(mysql, group_id, limit as u32)?;
            let items = format_history_messages_for_viewer(records, self.self_id.as_deref());
            Ok(serde_json::json!({
                "ok": true,
                "messages": items,
                "note": "Lines prefixed [self] are your own earlier messages; they are style reference only and do not identify the current sender.",
            }))
        })();

        Ok(result?.to_string())
    }
}

pub(crate) struct GetRecentUserMessagesTool {
    rdb_pool: Option<RelationalDbConnection>,
    _notification_target: ToolNotificationTarget,
}

impl GetRecentUserMessagesTool {
    pub(crate) fn new(
        rdb_pool: Option<RelationalDbConnection>,
        notification_target: ToolNotificationTarget,
    ) -> Self {
        Self {
            rdb_pool,
            _notification_target: notification_target,
        }
    }
}

impl Tool for GetRecentUserMessagesTool {
    fn spec(&self) -> Arc<dyn FunctionTool> {
        Arc::new(StaticFunctionToolSpec {
            name: "get_recent_user_messages",
            description:
                "获取某个用户最近的消息，可选限定在指定群内。仅在当前用户message意图不明确，分不清头绪的时候使用。",
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "sender_id": { "type": "string", "description": "要查询的 QQ 号" },
                    "group_id": { "type": "string", "description": "可选：仅查看该群内的消息" },
                    "limit": { "type": "integer", "description": "要查看的消息数量，默认 10，最大 50" }
                },
                "required": ["sender_id"]
            }),
        })
    }

    fn execute(&self, _call_content: &str, arguments: &Value) -> Result<String> {
        let result = (|| -> Result<Value> {
            let rdb_pool = self.rdb_pool.as_ref().ok_or_else(|| {
                Error::ValidationError("rdb_pool is required for message lookup".to_string())
            })?;
            let sender_id = optional_string_argument(arguments, "sender_id")
                .ok_or_else(|| Error::ValidationError("sender_id is required".to_string()))?;
            let group_id = optional_string_argument(arguments, "group_id");
            let limit = sanitize_positive_limit(
                arguments.get("limit").and_then(Value::as_i64),
                DEFAULT_HISTORY_TOOL_LIMIT,
                MAX_HISTORY_TOOL_LIMIT,
            );
            let RelationalDbConnection::MySql(mysql) = rdb_pool else {
                return Err(Error::ValidationError(
                    "rdb_pool must be a MySQL connection".to_string(),
                ));
            };
            let items = load_user_history(mysql, sender_id, group_id, limit as u32)?;
            Ok(serde_json::json!({
                "ok": true,
                "messages": items,
            }))
        })();

        Ok(result?.to_string())
    }
}
