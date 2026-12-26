pub mod archive;
use log::warn;
use redis::AsyncCommands;
use salvo::prelude::*;
use salvo::writing::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::Row as SqlxRow;
use std::collections::HashMap;
use zihuan_core::config::role_services::load_role_services;
use zihuan_core::ims_bot_adapter::models::message::MessageMediaRecord;
use zihuan_core::model_inference::nn::embedding::embedding_runtime_manager::RuntimeEmbeddingModelManager;
use zihuan_core::url_utils::{
    content_type_from_url, image_content_type_from_bytes, pct_encode, supported_image_content_type,
};

use crate::system_config::load_connections;
use zihuan_core::data_refs::RelationalDbConnection;
use zihuan_core::storage::memory::{
    prepare_behavioral, prepare_concept, ConceptMemoryWrite, PersonMemoryWrite,
};
use zihuan_core::storage::{
    build_relational_db_connection_for_connection, delete_elasticsearch_memory_record,
    delete_memory_record, get_elasticsearch_memory_record, get_memory_record,
    list_recent_memory_keys,
    resource_resolver::{self, build_rdb_ref},
    search_memory_content_by_vector, update_elasticsearch_behavioral_record,
    update_elasticsearch_concept_record, update_elasticsearch_person_record,
    upsert_behavioral_record, upsert_concept_record, upsert_elasticsearch_behavioral_record,
    upsert_elasticsearch_concept_record, upsert_elasticsearch_person_record, upsert_person_record,
    weaviate::build_weaviate_ref as build_storage_weaviate_ref,
    AgentMemoryAccessContext, ConnectionKind, MemoryRecord, MemorySearchHit, ObjectStorageConfig,
    RetrievalDatabase, RetrievalSchema,
};
use zihuan_ims_service::qq_chat::{
    list_message_rate_limit_usage, reset_message_rate_limit_usage, TurnSummary,
};

use crate::util::http::{render_bad_request, render_internal_error, render_not_found};

#[derive(Deserialize)]
pub struct QqChatRateLimitUsageQuery {
    pub agent_id: String,
}

#[derive(Deserialize)]
pub struct QqChatRateLimitUsageResetRequest {
    pub agent_id: String,
    pub sender_id: String,
}

#[derive(Serialize)]
struct MysqlExploreResponse {
    records: Vec<MessageRecordResponse>,
    total: i64,
    page: u32,
    page_size: u32,
}

#[derive(Serialize)]
struct MessageRecordResponse {
    message_id: String,
    sender_id: String,
    sender_name: String,
    send_time: String,
    group_id: Option<String>,
    group_name: Option<String>,
    content: String,
    content_full: String,
    at_target_list: Option<String>,
    media_json: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    media: Vec<MessageRecordMedia>,
    /// Preview of the message this row replies to, when the content carries a reply marker.
    #[serde(skip_serializing_if = "Option::is_none")]
    quote: Option<MessageRecordQuote>,
}

#[derive(Debug, Clone, Serialize)]
struct MessageRecordMedia {
    media_id: String,
    url: String,
    mime_type: Option<String>,
    name: Option<String>,
}

/// Parses a record row's `media_json` and resolves a preview URL for each image it
/// describes, preferring the cached RustFS copy over the original remote source.
fn message_record_media(
    media_json: Option<&str>,
    object_storage_connection_id: Option<&str>,
) -> Vec<MessageRecordMedia> {
    let Some(media_json) = media_json.map(str::trim).filter(|value| !value.is_empty()) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<MessageMediaRecord>>(media_json)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|record| {
            let rustfs_path =
                Some(record.rustfs_path.clone()).filter(|value| !value.trim().is_empty());
            let url = image_preview_url(
                rustfs_path.as_deref(),
                Some(record.original_source.as_str()),
                record.mime_type.as_deref(),
                object_storage_connection_id,
            )?;
            Some(MessageRecordMedia {
                media_id: record.media_id,
                url,
                mime_type: record.mime_type,
                name: record.name,
            })
        })
        .collect()
}

/// The message a `[Reply of message ID ...]` marker points at, enough for a preview.
#[derive(Debug, Clone, Serialize)]
struct MessageRecordQuote {
    message_id: String,
    sender_name: Option<String>,
    send_time: String,
    content: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    media: Vec<MessageRecordMedia>,
}

/// Characters of the quoted message kept in the preview.
const QUOTE_PREVIEW_MAX_CHARS: usize = 300;

/// Pulls the quoted message id out of a `[Reply of message ID ...]` marker.
fn extract_reply_message_id(content: &str) -> Option<&str> {
    const MARKER: &str = "[Reply of message ID ";
    let rest = content.split_once(MARKER)?.1;
    let id = rest.split(']').next()?.trim();
    (!id.is_empty()).then_some(id)
}

/// Attaches each record's quoted-message preview, leaving records without one untouched.
async fn attach_message_quotes(
    connection: &RelationalDbConnection,
    records: &mut [MessageRecordResponse],
    object_storage_connection_id: Option<&str>,
) -> zihuan_core::error::Result<()> {
    let mut seen = std::collections::HashSet::new();
    let quoted_ids: Vec<String> = records
        .iter()
        .filter_map(|record| extract_reply_message_id(&record.content))
        .filter(|id| seen.insert(id.to_string()))
        .map(ToOwned::to_owned)
        .collect();
    if quoted_ids.is_empty() {
        return Ok(());
    }
    let quotes = load_message_quotes(connection, &quoted_ids, object_storage_connection_id).await?;
    for record in records.iter_mut() {
        let Some(id) = extract_reply_message_id(&record.content) else {
            continue;
        };
        record.quote = quotes.get(id).cloned();
    }
    Ok(())
}

/// Loads the quoted messages' previews, concatenating chunked rows like the restore path does.
async fn load_message_quotes(
    connection: &RelationalDbConnection,
    quoted_ids: &[String],
    object_storage_connection_id: Option<&str>,
) -> zihuan_core::error::Result<HashMap<String, MessageRecordQuote>> {
    if quoted_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let placeholders = std::iter::repeat("?").take(quoted_ids.len()).collect::<Vec<_>>().join(", ");
    let sql = format!(
        "SELECT message_id, sender_name, send_time, content, media_json FROM message_record WHERE message_id IN ({placeholders}) ORDER BY id ASC"
    );
    macro_rules! fetch_quotes {
        ($pool:expr, $time:expr) => {{
            let mut query = sqlx::query(&sql);
            for id in quoted_ids {
                query = query.bind(id);
            }
            let rows = query.fetch_all($pool).await?;
            let mut quotes: HashMap<String, MessageRecordQuote> = HashMap::new();
            for row in rows {
                let message_id: String = row.try_get("message_id")?;
                let media_json: Option<String> = row.try_get("media_json").unwrap_or(None);
                let entry =
                    quotes.entry(message_id.clone()).or_insert_with(|| MessageRecordQuote {
                        message_id,
                        sender_name: row.try_get("sender_name").unwrap_or(None),
                        send_time: $time(&row),
                        content: String::new(),
                        // Only the first chunk carries the row's media_json.
                        media: message_record_media(
                            media_json.as_deref(),
                            object_storage_connection_id,
                        ),
                    });
                let content: String = row.try_get("content").unwrap_or_default();
                entry.content.push_str(&content);
            }
            for quote in quotes.values_mut() {
                if quote.content.chars().count() > QUOTE_PREVIEW_MAX_CHARS {
                    quote.content = truncate_preview(&quote.content, QUOTE_PREVIEW_MAX_CHARS);
                }
            }
            Ok(quotes)
        }};
    }
    match connection {
        RelationalDbConnection::MySql(config) => {
            let pool = config
                .pool
                .as_ref()
                .ok_or_else(|| zihuan_core::string_error!("mysql pool not available"))?;
            fetch_quotes!(pool, |row: &sqlx::mysql::MySqlRow| row
                .try_get::<chrono::NaiveDateTime, _>("send_time")
                .map(|time| time.format("%Y-%m-%d %H:%M:%S").to_string())
                .unwrap_or_default())
        }
        RelationalDbConnection::Sqlite(config) => {
            let pool = config
                .pool
                .as_ref()
                .ok_or_else(|| zihuan_core::string_error!("sqlite pool not available"))?;
            fetch_quotes!(pool, |row: &sqlx::sqlite::SqliteRow| row
                .try_get::<String, _>("send_time")
                .unwrap_or_default())
        }
    }
}

#[handler]
pub async fn query_qq_chat_rate_limit_usage(
    req: &mut Request,
    res: &mut Response,
    _depot: &mut Depot,
) {
    let query: QqChatRateLimitUsageQuery = match req.parse_queries() {
        Ok(query) => query,
        Err(err) => return render_bad_request(res, err.to_string()),
    };
    let agent_id = query.agent_id.trim();
    if agent_id.is_empty() {
        return render_bad_request(res, "agent_id is required".into());
    }

    let connection = match resolve_agent_rdb_connection(agent_id).await {
        Ok(connection) => connection,
        Err(err) => return render_internal_error(res, err),
    };
    match list_message_rate_limit_usage(&connection, agent_id).await {
        Ok(items) => res.render(Json(json!({ "items": items }))),
        Err(err) => render_internal_error(res, err),
    }
}

#[handler]
pub async fn reset_qq_chat_rate_limit_usage(
    req: &mut Request,
    res: &mut Response,
    _depot: &mut Depot,
) {
    let body: QqChatRateLimitUsageResetRequest = match req.parse_json().await {
        Ok(body) => body,
        Err(err) => return render_bad_request(res, err.to_string()),
    };
    let agent_id = body.agent_id.trim();
    let sender_id = body.sender_id.trim();
    if agent_id.is_empty() || sender_id.is_empty() {
        return render_bad_request(res, "agent_id and sender_id are required".into());
    }

    let connection = match resolve_agent_rdb_connection(agent_id).await {
        Ok(connection) => connection,
        Err(err) => return render_internal_error(res, err),
    };
    match reset_message_rate_limit_usage(&connection, agent_id, sender_id).await {
        Ok(deleted) => res.render(Json(json!({ "ok": true, "deleted": deleted }))),
        Err(err) => render_internal_error(res, err),
    }
}

#[handler]
pub async fn query_mysql(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let connection_id = match req.query::<String>("connection_id") {
        Some(id) => id,
        None => return render_bad_request(res, "connection_id is required".into()),
    };
    let page = req.query::<u32>("page").unwrap_or(1).max(1);
    let page_size = req.query::<u32>("page_size").unwrap_or(20).min(100).max(1);

    let connections = match load_connections() {
        Ok(c) => c,
        Err(e) => return render_internal_error(res, e),
    };

    let mysql_ref = match build_rdb_ref(Some(&connection_id), &connections).await {
        Ok(Some(zihuan_core::data_refs::RelationalDbConnection::MySql(r))) => r,
        Ok(Some(_)) => {
            return render_bad_request(res, "connection is not a MySQL connection".into())
        }
        Ok(None) => return render_bad_request(res, "connection not found".into()),
        Err(e) => return render_internal_error(res, e),
    };

    let pool = match mysql_ref.pool.as_ref() {
        Some(p) => p.clone(),
        None => return render_internal_error(res, "mysql pool not available"),
    };

    let message_id = req.query::<String>("message_id");
    let sender_id = req.query::<String>("sender_id");
    let sender_name = req.query::<String>("sender_name");
    let group_id = req.query::<String>("group_id");
    let content = req.query::<String>("content");
    let send_time_start = req.query::<String>("send_time_start");
    let send_time_end = req.query::<String>("send_time_end");

    let mut where_clauses = Vec::new();
    let mut bind_values: Vec<String> = Vec::new();

    if let Some(ref v) = message_id {
        if !v.is_empty() {
            where_clauses.push("message_id LIKE ?".to_string());
            bind_values.push(format!("%{}%", v));
        }
    }
    if let Some(ref v) = sender_id {
        if !v.is_empty() {
            where_clauses.push("sender_id LIKE ?".to_string());
            bind_values.push(format!("%{}%", v));
        }
    }
    if let Some(ref v) = sender_name {
        if !v.is_empty() {
            where_clauses.push("sender_name LIKE ?".to_string());
            bind_values.push(format!("%{}%", v));
        }
    }
    if let Some(ref v) = group_id {
        if !v.is_empty() {
            where_clauses.push("group_id LIKE ?".to_string());
            bind_values.push(format!("%{}%", v));
        }
    }
    if let Some(ref v) = content {
        if !v.is_empty() {
            where_clauses.push("content LIKE ?".to_string());
            bind_values.push(format!("%{}%", v));
        }
    }
    if let Some(ref v) = send_time_start {
        if !v.is_empty() {
            where_clauses.push("send_time >= ?".to_string());
            bind_values.push(v.clone());
        }
    }
    if let Some(ref v) = send_time_end {
        if !v.is_empty() {
            where_clauses.push("send_time <= ?".to_string());
            bind_values.push(v.clone());
        }
    }

    let where_sql = if where_clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", where_clauses.join(" AND "))
    };

    let count_sql = format!("SELECT COUNT(*) as cnt FROM message_record {where_sql}");
    let data_sql = format!(
        "SELECT message_id, sender_id, sender_name, send_time, group_id, group_name, content, at_target_list, media_json FROM message_record {where_sql} ORDER BY send_time DESC, id DESC LIMIT ? OFFSET ?"
    );

    let total: i64 = match {
        let mut query = sqlx::query(&count_sql);
        for val in &bind_values {
            query = query.bind(val);
        }
        async {
            let row = query.fetch_one(&pool).await?;
            let count: i64 = row.try_get("cnt")?;
            Ok::<i64, sqlx::Error>(count)
        }
        .await
    } {
        Ok(t) => t,
        Err(e) => return render_internal_error(res, format!("mysql count query failed: {e}")),
    };

    let offset = (page - 1) * page_size;
    let records = match {
        let mut query = sqlx::query(&data_sql);
        for val in &bind_values {
            query = query.bind(val);
        }
        query = query.bind(page_size).bind(offset);
        async {
            let rows = query.fetch_all(&pool).await?;
            let mut result = Vec::with_capacity(rows.len());
            for row in rows {
                let send_time: chrono::NaiveDateTime = row.try_get("send_time")?;
                let content_raw: String = row.try_get("content").unwrap_or_default();
                let content_display = truncate_preview(&content_raw, 500);
                result.push(MessageRecordResponse {
                    message_id: row.try_get("message_id").unwrap_or_default(),
                    sender_id: row.try_get("sender_id").unwrap_or_default(),
                    sender_name: row.try_get("sender_name").unwrap_or_default(),
                    send_time: send_time.format("%Y-%m-%d %H:%M:%S").to_string(),
                    group_id: row.try_get("group_id").unwrap_or(None),
                    group_name: row.try_get("group_name").unwrap_or(None),
                    content: content_display,
                    content_full: content_raw,
                    at_target_list: row.try_get("at_target_list").unwrap_or(None),
                    media_json: row.try_get("media_json").unwrap_or(None),
                    media: Vec::new(),
                    quote: None,
                });
            }
            Ok::<Vec<MessageRecordResponse>, sqlx::Error>(result)
        }
        .await
    } {
        Ok(r) => r,
        Err(e) => return render_internal_error(res, format!("mysql query failed: {e}")),
    };

    res.render(Json(MysqlExploreResponse { records, total, page, page_size }));
}

fn truncate_preview(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let preview = chars.by_ref().take(max_chars).collect::<String>();
    if chars.next().is_some() {
        format!("{preview}...")
    } else {
        preview
    }
}

// ── Redis ──────────────────────────────────────────────────────────────

#[derive(Serialize)]
struct RedisExploreResponse {
    keys: Vec<RedisKeyEntry>,
    total: usize,
    page: u32,
    page_size: u32,
    scan_cursor: u64,
}

#[derive(Serialize)]
struct RedisKeyEntry {
    key: String,
    key_type: String,
    ttl: i64,
    value_preview: Option<String>,
}

#[handler]
pub async fn query_redis(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let connection_id = match req.query::<String>("connection_id") {
        Some(id) => id,
        None => return render_bad_request(res, "connection_id is required".into()),
    };
    let pattern = req.query::<String>("pattern").unwrap_or_else(|| "*".to_string());
    let scan_cursor = req.query::<u64>("scan_cursor").unwrap_or(0);
    let page = req.query::<u32>("page").unwrap_or(1).max(1);
    let page_size = req.query::<u32>("page_size").unwrap_or(20).min(100).max(1);

    let connections = match load_connections() {
        Ok(c) => c,
        Err(e) => return render_internal_error(res, e),
    };

    let redis_ref = match resource_resolver::build_redis_ref(Some(&connection_id), &connections) {
        Ok(Some(r)) => r,
        Ok(None) => return render_bad_request(res, "connection not found".into()),
        Err(e) => return render_internal_error(res, e),
    };

    // Ensure connection is established
    {
        let mut cm = redis_ref.redis_cm.lock().await;
        if cm.is_none() {
            if let Some(ref url) = redis_ref.url {
                let client = match redis::Client::open(url.as_str()) {
                    Ok(c) => c,
                    Err(e) => {
                        return render_internal_error(res, format!("redis client open failed: {e}"))
                    }
                };
                match client.get_tokio_connection().await {
                    Ok(conn) => {
                        *cm = Some(conn);
                    }
                    Err(e) => {
                        return render_internal_error(res, format!("redis connect failed: {e}"))
                    }
                }
            } else {
                return render_bad_request(res, "redis connection has no url".into());
            }
        }
    }

    let mut cursor: u64 = scan_cursor;
    let mut all_keys: Vec<String> = Vec::new();
    let needed = (page * page_size) as usize;

    loop {
        let mut cm = redis_ref.redis_cm.lock().await;
        let conn = match cm.as_mut() {
            Some(c) => c,
            None => return render_bad_request(res, "redis connection lost".into()),
        };

        let (new_cursor, batch): (u64, Vec<String>) = match redis::cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(&pattern)
            .arg("COUNT")
            .arg(200u64)
            .query_async::<_, (u64, Vec<String>)>(conn)
            .await
        {
            Ok(result) => result,
            Err(e) => return render_internal_error(res, format!("redis SCAN failed: {e}")),
        };

        drop(cm);
        all_keys.extend(batch);
        cursor = new_cursor;

        if all_keys.len() >= needed || cursor == 0 {
            break;
        }
    }

    let total = all_keys.len();
    let start = ((page - 1) * page_size) as usize;
    let end = (start + page_size as usize).min(total);
    let page_keys: Vec<String> = if start < total {
        all_keys[start..end].to_vec()
    } else {
        Vec::new()
    };

    let mut entries = Vec::with_capacity(page_keys.len());
    for key in &page_keys {
        let mut cm = redis_ref.redis_cm.lock().await;
        let conn = match cm.as_mut() {
            Some(c) => c,
            None => break,
        };

        let key_type: String =
            match redis::cmd("TYPE").arg(key.as_str()).query_async::<_, String>(conn).await {
                Ok(t) => t,
                Err(_) => "unknown".to_string(),
            };

        let ttl: i64 = match conn.ttl::<_, i64>(key).await {
            Ok(t) => t,
            Err(_) => -2,
        };

        let value_preview = if key_type == "string" {
            match conn.get::<_, String>(key).await {
                Ok(v) => {
                    if v.len() > 500 {
                        Some(format!("{}...", &v[..500]))
                    } else {
                        Some(v)
                    }
                }
                Err(_) => None,
            }
        } else {
            None
        };

        entries.push(RedisKeyEntry {
            key: key.clone(),
            key_type,
            ttl,
            value_preview,
        });
    }

    res.render(Json(RedisExploreResponse {
        keys: entries,
        total,
        page,
        page_size,
        scan_cursor: cursor,
    }));
}

// ── RustFS ─────────────────────────────────────────────────────────────

#[derive(Serialize)]
struct RustfsExploreResponse {
    objects: Vec<RustfsObjectEntry>,
    prefixes: Vec<String>,
    total: usize,
    page: u32,
    page_size: u32,
}

#[derive(Serialize)]
struct RustfsObjectEntry {
    key: String,
    size: i64,
    last_modified: Option<String>,
    url: String,
}

#[handler]
pub async fn query_rustfs(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let connection_id = match req.query::<String>("connection_id") {
        Some(id) => id,
        None => return render_bad_request(res, "connection_id is required".into()),
    };
    let prefix = req.query::<String>("prefix").unwrap_or_default();
    let search = req.query::<String>("search");
    let page = req.query::<u32>("page").unwrap_or(1).max(1);
    let page_size = req.query::<u32>("page_size").unwrap_or(20).min(100).max(1);

    let connections = match load_connections() {
        Ok(c) => c,
        Err(e) => return render_internal_error(res, e),
    };

    let s3_ref = match resource_resolver::build_s3_ref(Some(&connection_id), &connections).await {
        Ok(Some(r)) => r,
        Ok(None) => return render_bad_request(res, "connection not found".into()),
        Err(e) => return render_internal_error(res, e),
    };

    let prefix_opt = if prefix.is_empty() {
        None
    } else {
        Some(prefix.as_str())
    };

    let output = match s3_ref.list_objects(prefix_opt, Some("/"), Some(1000)).await {
        Ok(o) => o,
        Err(e) => return render_internal_error(res, format!("S3 list_objects failed: {e}")),
    };

    let common_prefixes: Vec<String> = output
        .common_prefixes()
        .iter()
        .filter_map(|p| p.prefix().map(|s| s.to_string()))
        .collect();

    // collect metas to Generate URL with auth
    let object_metas: Vec<_> = output
        .contents()
        .iter()
        .filter_map(|obj| {
            let key = obj.key()?.to_string();
            let size = obj.size().unwrap_or(0);

            if let Some(ref s) = search {
                if !s.is_empty() && !key.contains(s.as_str()) {
                    return None;
                }
            }

            let last_modified = obj.last_modified().map(|dt| dt.to_string());
            Some((key, size, last_modified))
        })
        .collect();

    //generate URL with auth
    let mut objects = Vec::with_capacity(object_metas.len());
    for (key, size, last_modified) in object_metas {
        let url = s3_ref.object_url_for_key(&key).await.unwrap_or_default();
        objects.push(RustfsObjectEntry { key, size, last_modified, url });
    }

    let total = objects.len();
    let start = ((page - 1) * page_size) as usize;
    if start < total {
        objects = objects.split_off(start);
        objects.truncate(page_size as usize);
    } else {
        objects.clear();
    }

    res.render(Json(RustfsExploreResponse {
        objects,
        prefixes: common_prefixes,
        total,
        page,
        page_size,
    }));
}

// ── Weaviate ───────────────────────────────────────────────────────────

#[derive(Serialize)]
struct WeaviateExploreResponse {
    items: Vec<WeaviateSearchResult>,
    total: usize,
    limit: usize,
    class_name: String,
    schema: RetrievalSchema,
}

#[derive(Serialize)]
struct WeaviateSearchResult {
    object_id: Option<String>,
    distance: Option<f64>,
    properties: Value,
}

/// One memory mutation body, tagged by category: each category carries only its own
/// fields, mirroring the per-category record models.
#[derive(Deserialize)]
#[serde(tag = "category", rename_all = "snake_case")]
enum AgentMemoryMutationRequest {
    Concept {
        key: String,
        content: String,
        #[serde(default)]
        access_level: Option<u32>,
        #[serde(default)]
        starts_at: Option<String>,
        #[serde(default)]
        sender_id_list: Vec<String>,
        #[serde(default)]
        group_id_list: Vec<String>,
    },
    Person {
        qq_id: String,
        #[serde(default)]
        name: String,
        #[serde(default)]
        preferred_name: String,
        #[serde(default)]
        aliases: Vec<String>,
        #[serde(default)]
        impression: String,
        #[serde(default)]
        guideline: String,
        #[serde(default)]
        access_level: Option<u32>,
    },
    Behavioral {
        key: String,
        content: String,
        #[serde(default)]
        expires_at: Option<String>,
        #[serde(default)]
        access_level: Option<u32>,
        #[serde(default)]
        sender_id_list: Vec<String>,
        #[serde(default)]
        group_id_list: Vec<String>,
    },
}

impl AgentMemoryMutationRequest {
    fn category(&self) -> zihuan_core::storage::MemoryCategory {
        match self {
            Self::Concept { .. } => zihuan_core::storage::MemoryCategory::Concept,
            Self::Person { .. } => zihuan_core::storage::MemoryCategory::Person,
            Self::Behavioral { .. } => zihuan_core::storage::MemoryCategory::Behavioral,
        }
    }

    fn default_access_level(access_level: Option<u32>) -> u32 {
        access_level.unwrap_or(zihuan_core::storage::user_permission::ROLE_SELF_ACCESS_LEVEL)
    }

    /// The text the embedding model vectorizes for this record.
    fn embedding_text(&self) -> zihuan_core::error::Result<String> {
        Ok(match self {
            Self::Concept { key, content, .. } => format!("{key}\n{content}"),
            Self::Person {
                qq_id,
                name,
                preferred_name,
                aliases,
                impression,
                ..
            } => {
                format!("{qq_id}\n{name}\n{preferred_name}\n{}\n{impression}", aliases.join(" "))
            }
            Self::Behavioral { content, .. } => content.clone(),
        })
    }
}

#[handler]
pub async fn query_weaviate(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let connection_id = match req.query::<String>("connection_id") {
        Some(id) => id,
        None => return render_bad_request(res, "connection_id is required".into()),
    };
    let embedding_model_ref_id = match req.query::<String>("embedding_model_ref_id") {
        Some(id) => id,
        None => return render_bad_request(res, "embedding_model_ref_id is required".into()),
    };
    let query = req
        .query::<String>("query")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let limit = req.query::<usize>("limit").unwrap_or(10).clamp(1, 50);
    let schema = match req.query::<String>("schema") {
        Some(value) => match RetrievalSchema::parse(&value) {
            Ok(schema) => schema,
            Err(error) => return render_bad_request(res, error.to_string()),
        },
        None => RetrievalSchema::ConceptMemory,
    };

    let connections = match load_connections() {
        Ok(c) => c,
        Err(e) => return render_internal_error(res, e),
    };

    let connection = match resource_resolver::find_connection(&connections, &connection_id) {
        Ok(connection) => connection,
        Err(err) => return render_internal_error(res, err),
    };
    let ConnectionKind::Weaviate(weaviate) = &connection.kind else {
        return render_bad_request(res, "connection is not a weaviate connection".into());
    };

    let weaviate_ref = match build_storage_weaviate_ref(
        &weaviate.base_url,
        schema,
        weaviate.username.clone(),
        weaviate.password.clone(),
        weaviate.api_key.clone(),
        weaviate.auth_method,
    ) {
        Ok(weaviate_ref) => weaviate_ref,
        Err(err) => return render_internal_error(res, err),
    };

    let property_names = match list_weaviate_class_properties(&weaviate_ref) {
        Ok(properties) if !properties.is_empty() => properties,
        Ok(_) => return render_internal_error(res, "weaviate class has no readable properties"),
        Err(err) => return render_internal_error(res, err),
    };

    if schema.memory_category().is_some() {
        let access = AgentMemoryAccessContext {
            admin: true,
            skip_expiry_extend: true,
            ..Default::default()
        };
        let items = if let Some(query) = query {
            let embedding_model_ref_id = match req.query::<String>("embedding_model_ref_id") {
                Some(id) => id,
                None => {
                    return render_bad_request(
                        res,
                        "embedding_model_ref_id is required for memory semantic search".into(),
                    )
                }
            };
            let embedding_model = match RuntimeEmbeddingModelManager::shared()
                .get_or_create_embedding_model(&embedding_model_ref_id)
                .await
            {
                Ok(model) => model,
                Err(err) => return render_internal_error(res, err),
            };
            let vector = match tokio::task::block_in_place(|| embedding_model.inference(&query)) {
                Ok(vector) if !vector.is_empty() => vector,
                Ok(_) => {
                    return render_internal_error(res, "embedding model returned an empty vector")
                }
                Err(err) => return render_internal_error(res, err),
            };
            // The raw connection explorer displays the backend's own distance,
            // so it reads the low-level search instead of the normalized
            // [`RetrievalDatabase`] relevance.
            match search_memory_content_by_vector(&weaviate_ref, &access, &vector, limit) {
                Ok(items) => items,
                Err(err) => return render_internal_error(res, err),
            }
        } else {
            match list_recent_memory_keys(&weaviate_ref, &access, limit, None) {
                Ok(items) => items,
                Err(err) => return render_internal_error(res, err),
            }
        };
        let results = items
            .into_iter()
            .map(|item| WeaviateSearchResult {
                object_id: Some(item.record.object_id().to_string()),
                distance: item.distance,
                properties: serde_json::to_value(&item.record).expect("memory record serializes"),
            })
            .collect::<Vec<_>>();
        res.render(Json(WeaviateExploreResponse {
            total: results.len(),
            limit,
            class_name: weaviate_ref.class_name.clone(),
            schema,
            items: results,
        }));
        return;
    }

    let response = if let Some(query) = query {
        let embedding_model = match RuntimeEmbeddingModelManager::shared()
            .get_or_create_embedding_model(&embedding_model_ref_id)
            .await
        {
            Ok(model) => model,
            Err(err) => return render_internal_error(res, err),
        };

        let vector = match tokio::task::block_in_place(|| embedding_model.inference(&query)) {
            Ok(vector) if !vector.is_empty() => vector,
            Ok(_) => return render_internal_error(res, "embedding model returned an empty vector"),
            Err(err) => return render_internal_error(res, err),
        };

        let target_vector = match schema {
            RetrievalSchema::ImageSemantic => Some("description_vector".to_string()),
            RetrievalSchema::ConceptMemory
            | RetrievalSchema::PersonMemory
            | RetrievalSchema::BehavioralMemory
            | RetrievalSchema::QqMessage => None,
        };

        match weaviate_ref.query_near_vector(
            &weaviate_ref.class_name,
            &vector,
            target_vector.as_deref(),
            limit,
            &property_names,
            true,
            false,
        ) {
            Ok(value) => value,
            Err(err) => return render_internal_error(res, err),
        }
    } else {
        match weaviate_ref.query_all(&weaviate_ref.class_name, limit, &property_names) {
            Ok(value) => value,
            Err(err) => return render_internal_error(res, err),
        }
    };

    let items = response
        .get("data")
        .and_then(|value| value.get("Get"))
        .and_then(|value| value.get(&weaviate_ref.class_name))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(weaviate_search_result_from_value)
        .collect::<Vec<_>>();

    res.render(Json(WeaviateExploreResponse {
        total: items.len(),
        limit,
        class_name: weaviate_ref.class_name.clone(),
        schema,
        items,
    }));
}

#[handler]
pub async fn create_agent_memory(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let connection_id = match req.query::<String>("connection_id") {
        Some(id) => id,
        None => return render_bad_request(res, "connection_id is required".into()),
    };
    let embedding_model_ref_id = match req.query::<String>("embedding_model_ref_id") {
        Some(id) => id,
        None => return render_bad_request(res, "embedding_model_ref_id is required".into()),
    };
    let body: AgentMemoryMutationRequest = match req.parse_json().await {
        Ok(body) => body,
        Err(err) => return render_bad_request(res, err.to_string()),
    };
    let backend = match resolve_agent_memory_backend(&connection_id, body.category()) {
        Ok(backend) => backend,
        Err(err) => return render_internal_error(res, err),
    };
    let embedding_model = match RuntimeEmbeddingModelManager::shared()
        .get_or_create_embedding_model(&embedding_model_ref_id)
        .await
    {
        Ok(model) => model,
        Err(err) => return render_internal_error(res, err),
    };
    let vector =
        match tokio::task::block_in_place(|| embedding_model.inference(&body.embedding_text()?)) {
            Ok(vector) => vector,
            Err(err) => return render_internal_error(res, err),
        };
    let _write_guard = match zihuan_core::storage::MEMORY_MUTATION_LOCK.lock() {
        Ok(guard) => guard,
        Err(_) => return render_internal_error(res, "memory mutation lock poisoned"),
    };
    let result = write_agent_memory(&backend, body, Some(vector));
    match result {
        Ok(record) => res.render(Json(record)),
        Err(err) => render_internal_error(res, err),
    }
}

#[handler]
pub async fn update_agent_memory(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let connection_id = match req.query::<String>("connection_id") {
        Some(id) => id,
        None => return render_bad_request(res, "connection_id is required".into()),
    };
    let embedding_model_ref_id = match req.query::<String>("embedding_model_ref_id") {
        Some(id) => id,
        None => return render_bad_request(res, "embedding_model_ref_id is required".into()),
    };
    let object_id = req.param::<String>("object_id").unwrap_or_default();
    if object_id.trim().is_empty() {
        return render_bad_request(res, "object_id is required".into());
    }
    let body: AgentMemoryMutationRequest = match req.parse_json().await {
        Ok(body) => body,
        Err(err) => return render_bad_request(res, err.to_string()),
    };
    let backend = match resolve_agent_memory_backend(&connection_id, body.category()) {
        Ok(backend) => backend,
        Err(err) => return render_internal_error(res, err),
    };
    let embedding_model = match RuntimeEmbeddingModelManager::shared()
        .get_or_create_embedding_model(&embedding_model_ref_id)
        .await
    {
        Ok(model) => model,
        Err(err) => return render_internal_error(res, err),
    };
    let vector =
        match tokio::task::block_in_place(|| embedding_model.inference(&body.embedding_text()?)) {
            Ok(vector) => vector,
            Err(err) => return render_internal_error(res, err),
        };
    let _write_guard = match zihuan_core::storage::MEMORY_MUTATION_LOCK.lock() {
        Ok(guard) => guard,
        Err(_) => return render_internal_error(res, "memory mutation lock poisoned"),
    };
    let result = write_agent_memory_at(&backend, &object_id, body, Some(vector));
    match result {
        Ok(record) => res.render(Json(record)),
        Err(err) => render_internal_error(res, err),
    }
}

/// Upserts one memory record from the tagged request body on the resolved backend.
fn write_agent_memory(
    backend: &AgentMemoryBackendRef,
    body: AgentMemoryMutationRequest,
    vector: Option<Vec<f32>>,
) -> zihuan_core::error::Result<MemoryRecord> {
    match body {
        AgentMemoryMutationRequest::Concept {
            key,
            content,
            access_level,
            starts_at,
            sender_id_list,
            group_id_list,
        } => {
            let prepared = prepare_concept(&ConceptMemoryWrite {
                key,
                content,
                access_level: AgentMemoryMutationRequest::default_access_level(access_level),
                starts_at,
                sender_id_list,
                group_id_list,
            })?;
            match backend {
                AgentMemoryBackendRef::Weaviate(reference) => {
                    upsert_concept_record(reference, &prepared, vector)
                }
                AgentMemoryBackendRef::Elasticsearch(reference) => {
                    upsert_elasticsearch_concept_record(
                        reference,
                        &prepared,
                        vector.unwrap_or_default(),
                    )
                }
            }
        }
        AgentMemoryMutationRequest::Person {
            qq_id,
            name,
            preferred_name,
            aliases,
            impression,
            guideline,
            access_level,
        } => {
            let write = PersonMemoryWrite {
                profile: zihuan_core::storage::PersonMemory {
                    qq_id,
                    name,
                    preferred_name,
                    aliases,
                    impression,
                    guideline,
                },
                access_level: AgentMemoryMutationRequest::default_access_level(access_level),
            };
            match backend {
                AgentMemoryBackendRef::Weaviate(reference) => {
                    upsert_person_record(reference, &write, vector)
                }
                AgentMemoryBackendRef::Elasticsearch(reference) => {
                    upsert_elasticsearch_person_record(
                        reference,
                        &write,
                        vector.unwrap_or_default(),
                    )
                }
            }
        }
        AgentMemoryMutationRequest::Behavioral {
            key,
            content,
            expires_at,
            access_level,
            sender_id_list,
            group_id_list,
        } => {
            let prepared = prepare_behavioral(&zihuan_core::storage::BehavioralMemoryWrite {
                key,
                content,
                access_level: AgentMemoryMutationRequest::default_access_level(access_level),
                expires_at,
                sender_id_list,
                group_id_list,
            })?;
            match backend {
                AgentMemoryBackendRef::Weaviate(reference) => {
                    upsert_behavioral_record(reference, &prepared, vector)
                }
                AgentMemoryBackendRef::Elasticsearch(reference) => {
                    upsert_elasticsearch_behavioral_record(
                        reference,
                        &prepared,
                        vector.unwrap_or_default(),
                    )
                }
            }
        }
    }
}

/// Admin update at an explicit object id; identity fields must match the stored record.
fn write_agent_memory_at(
    backend: &AgentMemoryBackendRef,
    object_id: &str,
    body: AgentMemoryMutationRequest,
    vector: Option<Vec<f32>>,
) -> zihuan_core::error::Result<MemoryRecord> {
    match body {
        AgentMemoryMutationRequest::Concept {
            key,
            content,
            access_level,
            starts_at,
            sender_id_list,
            group_id_list,
        } => {
            let prepared = prepare_concept(&ConceptMemoryWrite {
                key,
                content,
                access_level: AgentMemoryMutationRequest::default_access_level(access_level),
                starts_at,
                sender_id_list,
                group_id_list,
            })?;
            match backend {
                AgentMemoryBackendRef::Weaviate(reference) => {
                    zihuan_core::storage::update_concept_record(
                        reference, object_id, &prepared, vector,
                    )
                }
                AgentMemoryBackendRef::Elasticsearch(reference) => {
                    update_elasticsearch_concept_record(
                        reference,
                        object_id,
                        &prepared,
                        vector.unwrap_or_default(),
                    )
                }
            }
        }
        AgentMemoryMutationRequest::Person {
            qq_id,
            name,
            preferred_name,
            aliases,
            impression,
            guideline,
            access_level,
        } => {
            let write = PersonMemoryWrite {
                profile: zihuan_core::storage::PersonMemory {
                    qq_id,
                    name,
                    preferred_name,
                    aliases,
                    impression,
                    guideline,
                },
                access_level: AgentMemoryMutationRequest::default_access_level(access_level),
            };
            match backend {
                AgentMemoryBackendRef::Weaviate(reference) => {
                    zihuan_core::storage::update_person_record(reference, object_id, &write, vector)
                }
                AgentMemoryBackendRef::Elasticsearch(reference) => {
                    update_elasticsearch_person_record(
                        reference,
                        object_id,
                        &write,
                        vector.unwrap_or_default(),
                    )
                }
            }
        }
        AgentMemoryMutationRequest::Behavioral {
            key,
            content,
            expires_at,
            access_level,
            sender_id_list,
            group_id_list,
        } => {
            let prepared = prepare_behavioral(&zihuan_core::storage::BehavioralMemoryWrite {
                key,
                content,
                access_level: AgentMemoryMutationRequest::default_access_level(access_level),
                expires_at,
                sender_id_list,
                group_id_list,
            })?;
            match backend {
                AgentMemoryBackendRef::Weaviate(reference) => {
                    zihuan_core::storage::update_behavioral_record(
                        reference, object_id, &prepared, vector,
                    )
                }
                AgentMemoryBackendRef::Elasticsearch(reference) => {
                    update_elasticsearch_behavioral_record(
                        reference,
                        object_id,
                        &prepared,
                        vector.unwrap_or_default(),
                    )
                }
            }
        }
    }
}

#[handler]
pub async fn delete_agent_memory(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let connection_id = match req.query::<String>("connection_id") {
        Some(id) => id,
        None => return render_bad_request(res, "connection_id is required".into()),
    };
    let object_id = req.param::<String>("object_id").unwrap_or_default();
    if object_id.trim().is_empty() {
        return render_bad_request(res, "object_id is required".into());
    }
    let backend = match resolve_agent_memory_backend(
        &connection_id,
        req.query::<String>("category")
            .and_then(|category| serde_json::from_value(json!(category)).ok())
            .unwrap_or_default(),
    ) {
        Ok(backend) => backend,
        Err(err) => return render_internal_error(res, err),
    };
    let _write_guard = match zihuan_core::storage::MEMORY_MUTATION_LOCK.lock() {
        Ok(guard) => guard,
        Err(_) => return render_internal_error(res, "memory mutation lock poisoned"),
    };
    let result = match &backend {
        AgentMemoryBackendRef::Weaviate(reference) => delete_memory_record(reference, &object_id),
        AgentMemoryBackendRef::Elasticsearch(reference) => {
            delete_elasticsearch_memory_record(reference, &object_id)
        }
    };
    match result {
        Ok(()) => res.render(Json(serde_json::json!({ "ok": true }))),
        Err(err) => render_internal_error(res, err),
    }
}

#[handler]
pub async fn get_agent_memory(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let connection_id = match req.query::<String>("connection_id") {
        Some(id) => id,
        None => return render_bad_request(res, "connection_id is required".into()),
    };
    let object_id = req.param::<String>("object_id").unwrap_or_default();
    if object_id.trim().is_empty() {
        return render_bad_request(res, "object_id is required".into());
    }
    let backend = match resolve_agent_memory_backend(
        &connection_id,
        req.query::<String>("category")
            .and_then(|category| serde_json::from_value(json!(category)).ok())
            .unwrap_or_default(),
    ) {
        Ok(backend) => backend,
        Err(err) => return render_internal_error(res, err),
    };
    let result = match &backend {
        AgentMemoryBackendRef::Weaviate(reference) => get_memory_record(reference, &object_id),
        AgentMemoryBackendRef::Elasticsearch(reference) => {
            get_elasticsearch_memory_record(reference, &object_id)
        }
    };
    match result {
        Ok(record) => res.render(Json(record)),
        Err(err) => render_internal_error(res, err),
    }
}

fn list_weaviate_class_properties(
    weaviate_ref: &zihuan_core::weaviate::WeaviateRef,
) -> zihuan_core::error::Result<Vec<String>> {
    let schema = weaviate_ref.schema()?;
    Ok(schema
        .get("classes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|class| {
            class
                .get("class")
                .and_then(Value::as_str)
                .map(|name| name == weaviate_ref.class_name)
                .unwrap_or(false)
        })
        .and_then(|class| class.get("properties"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|property| {
            property
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(ToOwned::to_owned)
        })
        .collect())
}

fn weaviate_search_result_from_value(value: Value) -> WeaviateSearchResult {
    let object_id = value
        .get("_additional")
        .and_then(|extra| extra.get("id"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let distance = value
        .get("_additional")
        .and_then(|extra| extra.get("distance"))
        .and_then(Value::as_f64);

    let mut properties = match value {
        Value::Object(object) => object,
        _ => Map::new(),
    };
    properties.remove("_additional");

    WeaviateSearchResult {
        object_id,
        distance,
        properties: Value::Object(properties),
    }
}

enum AgentMemoryBackendRef {
    Weaviate(std::sync::Arc<zihuan_core::weaviate::WeaviateRef>),
    Elasticsearch(std::sync::Arc<zihuan_core::storage::ElasticsearchRef>),
}

/// Resolves the agent-memory collection for whichever retrieval backend hosts the service's
/// store, so admin mutations work on both Weaviate and Elasticsearch.
fn resolve_agent_memory_backend(
    connection_id: &str,
    category: zihuan_core::storage::MemoryCategory,
) -> zihuan_core::error::Result<AgentMemoryBackendRef> {
    let connections = load_connections()?;
    let connection = resource_resolver::find_connection(&connections, connection_id)?;
    match &connection.kind {
        ConnectionKind::Weaviate(weaviate) => {
            Ok(AgentMemoryBackendRef::Weaviate(build_storage_weaviate_ref(
                &weaviate.base_url,
                category.schema(),
                weaviate.username.clone(),
                weaviate.password.clone(),
                weaviate.api_key.clone(),
                weaviate.auth_method,
            )?))
        }
        ConnectionKind::Elasticsearch(_) => {
            let reference = resource_resolver::build_elasticsearch_ref(
                Some(connection_id),
                &connections,
                category.schema(),
            )?
            .ok_or_else(|| {
                zihuan_core::error::Error::ValidationError(
                    "memory connection is not configured".to_string(),
                )
            })?;
            Ok(AgentMemoryBackendRef::Elasticsearch(reference))
        }
        _ => Err(zihuan_core::error::Error::ValidationError(
            "connection is not a retrieval store (weaviate or elasticsearch)".to_string(),
        )),
    }
}

#[derive(Serialize)]
struct ServiceMemoryResponse {
    items: Vec<ServiceMemoryItem>,
    backend: &'static str,
    mutable: bool,
}

#[derive(Serialize)]
struct ServiceMemoryItem {
    #[serde(flatten)]
    record: zihuan_core::storage::MemoryRecord,
    match_kinds: Vec<&'static str>,
    score: Option<f64>,
    backend: &'static str,
    mutable: bool,
}

#[derive(Serialize)]
struct ServiceImageResponse {
    items: Vec<ServiceImageItem>,
    backend: &'static str,
}

#[derive(Serialize)]
struct ServiceImageItem {
    object_id: String,
    media_id: Option<String>,
    name: Option<String>,
    description: Option<String>,
    original_source: Option<String>,
    rustfs_path: Option<String>,
    mime_type: Option<String>,
    source: Option<String>,
    url: Option<String>,
    match_kinds: Vec<&'static str>,
    score: Option<f64>,
    backend: &'static str,
}

#[handler]
pub async fn query_service_messages(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let service_id = req.param::<String>("service_id").unwrap_or_default();
    let resolved = if let Some(id) = req.param::<String>("library_id") {
        library_rdb(&id).await
    } else {
        resolve_agent_rdb_connection(&service_id).await
    };
    let connection = match resolved {
        Ok(connection) => connection,
        Err(error) => return render_bad_request(res, error.to_string()),
    };
    let page = req.query::<u32>("page").unwrap_or(1).max(1);
    let page_size = req.query::<u32>("page_size").unwrap_or(20).clamp(1, 100);
    let filters = [
        "message_id",
        "sender_id",
        "sender_name",
        "group_id",
        "content",
        "send_time_start",
        "send_time_end",
    ]
    .into_iter()
    .map(|key| (key, req.query::<String>(key).unwrap_or_default()))
    .filter(|(_, value)| !value.trim().is_empty())
    .collect::<Vec<_>>();
    // The service's own RustFS connection is what cached the images, so its id rides on every
    // preview URL for the media proxy to resolve.
    let object_storage_connection_id = load_role_services()
        .ok()
        .and_then(|agents| agents.into_iter().find(|agent| agent.id == service_id))
        .and_then(|agent| zihuan_service::role::object_storage_connection_id(&agent));
    match query_service_message_rows(
        connection,
        &filters,
        page,
        page_size,
        object_storage_connection_id.as_deref(),
    )
    .await
    {
        Ok((records, total)) => {
            res.render(Json(MysqlExploreResponse { records, total, page, page_size }))
        }
        Err(error) => render_internal_error(res, error),
    }
}

async fn query_service_message_rows(
    connection: RelationalDbConnection,
    filters: &[(&str, String)],
    page: u32,
    page_size: u32,
    object_storage_connection_id: Option<&str>,
) -> zihuan_core::error::Result<(Vec<MessageRecordResponse>, i64)> {
    let mut where_clauses = Vec::new();
    let mut values = Vec::new();
    for (key, value) in filters {
        let clause = match *key {
            "message_id" | "sender_id" | "sender_name" | "group_id" | "content" => {
                format!("{key} LIKE ?")
            }
            "send_time_start" => "send_time >= ?".to_string(),
            "send_time_end" => "send_time <= ?".to_string(),
            _ => continue,
        };
        where_clauses.push(clause);
        values.push(if key.starts_with("send_time") {
            value.clone()
        } else {
            format!("%{value}%")
        });
    }
    let where_sql = if where_clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", where_clauses.join(" AND "))
    };
    let count_sql = format!("SELECT COUNT(*) AS cnt FROM message_record {where_sql}");
    let data_sql = format!("SELECT message_id, sender_id, sender_name, send_time, group_id, group_name, content, at_target_list, media_json FROM message_record {where_sql} ORDER BY send_time DESC, id DESC LIMIT ? OFFSET ?");
    macro_rules! fetch_records {
        ($pool:expr, $time:expr) => {{
            let mut count_query = sqlx::query(&count_sql);
            for value in &values {
                count_query = count_query.bind(value);
            }
            let total: i64 = count_query.fetch_one($pool).await?.try_get("cnt")?;
            let mut data_query = sqlx::query(&data_sql);
            for value in &values {
                data_query = data_query.bind(value);
            }
            let rows =
                data_query.bind(page_size).bind((page - 1) * page_size).fetch_all($pool).await?;
            let mut records = Vec::with_capacity(rows.len());
            for row in rows {
                let media_json: Option<String> = row.try_get("media_json").unwrap_or(None);
                let media =
                    message_record_media(media_json.as_deref(), object_storage_connection_id);
                let content_full: String = row.try_get("content").unwrap_or_default();
                let content = truncate_preview(&content_full, 500);
                records.push(MessageRecordResponse {
                    message_id: row.try_get("message_id").unwrap_or_default(),
                    sender_id: row.try_get("sender_id").unwrap_or_default(),
                    sender_name: row.try_get("sender_name").unwrap_or_default(),
                    send_time: $time(&row),
                    group_id: row.try_get("group_id").unwrap_or(None),
                    group_name: row.try_get("group_name").unwrap_or(None),
                    content,
                    content_full,
                    at_target_list: row.try_get("at_target_list").unwrap_or(None),
                    media_json,
                    media,
                    quote: None,
                });
            }
            Ok((records, total))
        }};
    }
    let fetched: zihuan_core::error::Result<(Vec<MessageRecordResponse>, i64)> = match &connection {
        RelationalDbConnection::MySql(config) => {
            let pool = config
                .pool
                .as_ref()
                .ok_or_else(|| zihuan_core::string_error!("mysql pool not available"))?;
            fetch_records!(pool, |row: &sqlx::mysql::MySqlRow| row
                .try_get::<chrono::NaiveDateTime, _>("send_time")
                .map(|time| time.format("%Y-%m-%d %H:%M:%S").to_string())
                .unwrap_or_default())
        }
        RelationalDbConnection::Sqlite(config) => {
            let pool = config
                .pool
                .as_ref()
                .ok_or_else(|| zihuan_core::string_error!("sqlite pool not available"))?;
            fetch_records!(pool, |row: &sqlx::sqlite::SqliteRow| row
                .try_get::<String, _>("send_time")
                .unwrap_or_default())
        }
    };
    let (mut records, total) = fetched?;
    attach_message_quotes(&connection, &mut records, object_storage_connection_id.as_deref())
        .await?;
    Ok((records, total))
}

#[handler]
pub async fn query_service_memories(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let service_id = req.param::<String>("service_id").unwrap_or_default();
    let query = req
        .query::<String>("query")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let limit = req.query::<usize>("limit").unwrap_or(20).clamp(1, 50);
    if req.param::<String>("library_id").as_deref() == Some("__local_markdown__") {
        let result = tokio::task::spawn_blocking(move || {
            zihuan_core::storage::LocalMemoryStore::in_app_data_dir().list(query.as_deref(), limit)
        })
        .await;
        return match result {
            Ok(Ok(hits)) => res.render(Json(ServiceMemoryResponse {
                items: memory_items(hits, "recent", "local_markdown", false),
                backend: "local_markdown",
                mutable: false,
            })),
            Ok(Err(error)) => render_internal_error(res, error),
            Err(error) => render_internal_error(res, error),
        };
    }
    let (retrieval_store_id, embedding_id, connections, _owner) =
        match explorer_store(req, &service_id) {
            Ok(value) => value,
            Err(error) => return render_bad_request(res, error.to_string()),
        };
    let Some(connection_id) = retrieval_store_id else {
        return render_bad_request(res, "Service has no memory store configured".into());
    };
    let store =
        match zihuan_core::retrieval::RetrievalStoreRef::resolve(&connection_id, &connections) {
            Ok(store) => store,
            Err(error) => return render_bad_request(res, error.to_string()),
        };
    let backend_name = store.backend().as_str();
    let model = if query.is_some() && (embedding_id.is_some() || !service_id.is_empty()) {
        let Some(model_id) = embedding_id.as_deref() else {
            return render_bad_request(
                res,
                "Service has no memory embedding model configured".into(),
            );
        };
        match RuntimeEmbeddingModelManager::shared()
            .get_or_create_embedding_model(model_id)
            .await
        {
            Ok(model) => Some(model),
            Err(error) => return render_internal_error(res, error),
        }
    } else {
        None
    };
    let queried = query.is_some();
    let sort_query = query.clone();
    let results = tokio::task::spawn_blocking(move || {
        let backend = zihuan_core::agent::tools::memory::MemoryBackend::RetrievalStore(
            std::sync::Arc::new(store),
        );
        // Explorer requests always inspect fresh records and never renew behavioral expiry.
        let access = AgentMemoryAccessContext {
            admin: true,
            skip_expiry_extend: true,
            ..Default::default()
        };
        zihuan_core::agent::tools::memory::full_search_memory(
            &backend,
            model.as_deref(),
            &access,
            query.as_deref(),
            limit,
        )
    })
    .await;
    let batches = match results {
        Ok(Ok(batches)) => batches,
        Ok(Err(error)) => return render_internal_error(res, error),
        Err(error) => return render_internal_error(res, error),
    };
    let mut hits: Vec<_> = batches.into_iter().flat_map(|(_, hits)| hits).collect();
    if let Some(query) = sort_query.as_deref() {
        zihuan_core::storage::memory::sort_memory_search_hits(query, &mut hits);
    } else {
        hits.sort_by(|a, b| b.record.updated_at().cmp(a.record.updated_at()));
    }
    hits.truncate(limit);
    res.render(Json(ServiceMemoryResponse {
        items: memory_items(hits, if queried { "hybrid" } else { "recent" }, backend_name, true),
        backend: backend_name,
        mutable: true,
    }));
}

#[handler]
pub async fn query_service_images(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let service_id = req.param::<String>("service_id").unwrap_or_default();
    let name_query = req
        .query::<String>("name_query")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let description_query = req
        .query::<String>("description_query")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let limit = req.query::<usize>("limit").unwrap_or(20).clamp(1, 50);
    let (retrieval_store_id, embedding_id, connections, owner) =
        match explorer_store(req, &service_id) {
            Ok(value) => value,
            Err(error) => return render_bad_request(res, error.to_string()),
        };
    let object_storage_connection_id =
        owner.as_ref().and_then(zihuan_service::role::object_storage_connection_id);
    let object_storage_connection_id = object_storage_connection_id.as_deref();
    let (name_vector, description_vector) = match embedding_vectors(
        embedding_id.as_deref(),
        name_query.as_deref(),
        description_query.as_deref(),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return render_internal_error(res, error),
    };
    let Some(connection_id) = retrieval_store_id else {
        return render_bad_request(res, "Service has no image store configured".into());
    };
    let Some(kind) = retrieval_backend_for_connection(&connections, &connection_id) else {
        return render_bad_request(res, "image connection is not configured".into());
    };
    if matches!(kind, ConnectionKind::Weaviate(_)) {
        let reference = match resource_resolver::build_weaviate_ref(
            Some(&connection_id),
            &connections,
            RetrievalSchema::ImageSemantic,
        ) {
            Ok(Some(reference)) => reference,
            Ok(None) => {
                return render_bad_request(res, "image connection is not configured".into())
            }
            Err(error) => return render_internal_error(res, error),
        };
        let hits = match reference.search_images(
            name_query.as_deref(),
            description_query.as_deref(),
            name_vector.as_deref(),
            description_vector.as_deref(),
            limit,
        ) {
            Ok(hits) => hits,
            Err(error) => return render_internal_error(res, error),
        };
        let items = hits
            .into_iter()
            .map(|hit| {
                image_item(
                    hit.object_id,
                    &hit.properties,
                    hit.match_kinds,
                    hit.score,
                    "weaviate",
                    object_storage_connection_id,
                )
            })
            .collect();
        res.render(Json(ServiceImageResponse { items, backend: "weaviate" }));
        return;
    }
    let reference = match resource_resolver::build_elasticsearch_ref(
        Some(&connection_id),
        &connections,
        RetrievalSchema::ImageSemantic,
    ) {
        Ok(Some(reference)) => reference,
        Ok(None) => return render_bad_request(res, "image connection is not configured".into()),
        Err(error) => return render_internal_error(res, error),
    };
    let hits = match reference.search_images(
        name_query.as_deref(),
        description_query.as_deref(),
        name_vector.as_deref(),
        description_vector.as_deref(),
        limit,
    ) {
        Ok(hits) => hits,
        Err(error) => return render_internal_error(res, error),
    };
    let items = hits
        .into_iter()
        .map(|hit| {
            image_item(
                hit.object_id,
                &hit.properties,
                hit.match_kinds,
                hit.score,
                "elasticsearch",
                object_storage_connection_id,
            )
        })
        .collect();
    res.render(Json(ServiceImageResponse { items, backend: "elasticsearch" }));
}

/// Conversation participants come exclusively from durable role sessions.
#[handler]
pub async fn query_service_chat_users(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let service_id = req.param::<String>("service_id").unwrap_or_default();
    let page = req.query::<i64>("page").unwrap_or(1).max(1);
    let page_size = req.query::<i64>("page_size").unwrap_or(20).clamp(1, 100);
    let query = req.query::<String>("query");
    let connection = match resolve_agent_rdb_connection(&service_id).await {
        Ok(value) => value,
        Err(error) => return render_internal_error(res, error.to_string()),
    };
    let backend = context_backend(&service_id).await;
    match zihuan_core::storage::context_store::sessions(&connection, &service_id, (page - 1) * page_size, page_size, query.as_deref()).await {
        Ok((users, total)) => res.render(Json(serde_json::json!({"backend": backend, "users": users, "total": total, "page": page, "page_size": page_size}))),
        Err(error) => render_internal_error(res, error.to_string()),
    }
}

async fn context_backend(service: &str) -> &'static str {
    if let Some(cache) = zihuan_core::qq_context::qq_chat_history_cache(service) {
        if matches!(cache.backend().await, zihuan_core::qq_context::QqChatContextBackend::Redis) {
            return "redis";
        }
    }
    "memory"
}

/// The live conversation context the role agent currently holds for one sender, in message
/// order. Read straight from the agent's cache; the system prompt is split out of the first
/// user message for readability.
#[handler]
pub async fn query_service_chat_context(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    use zihuan_core::storage::context_store;
    let service = req.param::<String>("service_id").unwrap_or_default();
    let sender = req.query::<String>("sender_id").unwrap_or_default();
    if sender.trim().is_empty() {
        return render_bad_request(res, "sender_id is required".into());
    }
    let connection = match resolve_agent_rdb_connection(&service).await {
        Ok(value) => value,
        Err(error) => return render_internal_error(res, error.to_string()),
    };
    let window = match context_store::window(&connection, &service, &sender).await {
        Ok(value) => value.unwrap_or_default(),
        Err(error) => return render_internal_error(res, error.to_string()),
    };
    let before = req.query::<String>("before");
    let cursor: Option<(String, String)> = match before {
        Some(raw) => match serde_json::from_str(&raw) {
            Ok(value) => Some(value),
            Err(_) => return render_bad_request(res, "invalid history cursor".into()),
        },
        None => None,
    };
    let mut current_ids = window.turn_ids.clone();
    // An accepted turn is visible before its final messages enter the model window.
    let mut current =
        match context_store::turns(&connection, &service, &sender, Some(&current_ids), None, 10000)
            .await
        {
            Ok(value) => value,
            Err(error) => return render_internal_error(res, error.to_string()),
        };
    let recent = match context_store::turns(&connection, &service, &sender, None, None, 100).await {
        Ok(value) => value,
        Err(error) => return render_internal_error(res, error.to_string()),
    };
    for turn in recent.iter().filter(|turn| turn["status"] == "running") {
        if let Some(id) = turn["turn_id"].as_str() {
            if !current_ids.iter().any(|existing| existing == id) {
                current_ids.push(id.to_string());
                current.push(turn.clone());
            }
        }
    }
    let mut archived = Vec::new();
    let mut position = cursor;
    let mut exhausted = false;
    while archived.len() < 20 {
        let rows = match context_store::turns(
            &connection,
            &service,
            &sender,
            None,
            position.as_ref().map(|(time, id)| (time.as_str(), id.as_str())),
            100,
        )
        .await
        {
            Ok(value) => value,
            Err(error) => return render_internal_error(res, error.to_string()),
        };
        if rows.is_empty() {
            exhausted = true;
            break;
        }
        for turn in rows {
            position = Some((
                turn["cursor_time"].as_str().unwrap().to_string(),
                turn["turn_id"].as_str().unwrap().to_string(),
            ));
            if !current_ids.iter().any(|id| turn["turn_id"] == *id) {
                archived.push(turn);
            }
            if archived.len() == 20 {
                break;
            }
        }
    }
    current.sort_by(|a, b| {
        (a["created_at"].as_str(), a["turn_id"].as_str())
            .cmp(&(b["created_at"].as_str(), b["turn_id"].as_str()))
    });
    archived.reverse();
    let config = load_service_and_connections(&service).ok();
    let object_id = config
        .as_ref()
        .and_then(|(role, _)| zihuan_service::role::object_storage_connection_id(role));
    for turn in current.iter_mut().chain(archived.iter_mut()) {
        if let Some(media) = turn["media"].as_array_mut() {
            for item in media {
                item["url"] = serde_json::json!(image_preview_url(
                    item["rustfs_path"].as_str(),
                    item["original_source"].as_str(),
                    item["mime_type"].as_str(),
                    object_id.as_deref()
                ));
            }
        } else {
            turn["media"] = serde_json::json!([]);
        }
    }
    let input: u64 =
        current.iter().filter_map(|turn| turn["usage"]["prompt_tokens"].as_u64()).sum();
    let output: u64 = current
        .iter()
        .filter_map(|turn| turn["usage"]["completion_tokens"].as_u64())
        .sum();
    let cached: u64 = current
        .iter()
        .filter_map(|turn| turn["usage"]["cached_prompt_tokens"].as_u64())
        .sum();
    let has_cache_stats =
        current.iter().any(|turn| turn["usage"]["cached_prompt_tokens"].is_number());
    res.render(Json(serde_json::json!({
        "backend": context_backend(&service).await, "sender_id": sender, "entries": [], "turns": current, "archived": archived,
        "estimated_context_tokens": window.estimated_tokens, "window_version": window.version, "current_turn_ids": current_ids,
        "compacted": window.compacted, "association_incomplete": window.association_incomplete,
        "next_cursor": if exhausted { None } else { position.map(|cursor| serde_json::to_string(&cursor).unwrap()) },
        "input_tokens": input, "output_tokens": output, "average_cache_hit_rate": if has_cache_stats && input > 0 { Some(cached as f64 / input as f64) } else { None },
        "context_limit_tokens": config.as_ref().and_then(|(role, _)| primary_context_limit_tokens(role)),
    })));
}

#[handler]
pub async fn query_service_chat_steps(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let service = req.param::<String>("service_id").unwrap_or_default();
    let sender = req.query::<String>("sender_id").unwrap_or_default();
    let turn = req.param::<String>("turn_id").unwrap_or_default();
    let step = req.param::<String>("step_id");
    if sender.trim().is_empty() {
        return render_bad_request(res, "sender_id is required".into());
    }
    let connection = match resolve_agent_rdb_connection(&service).await {
        Ok(value) => value,
        Err(error) => return render_internal_error(res, error.to_string()),
    };
    match zihuan_core::storage::context_store::steps(
        &connection,
        &service,
        &sender,
        &turn,
        step.as_deref(),
    )
    .await
    {
        Ok(items) => res.render(Json(serde_json::json!({"items": items}))),
        Err(error) => render_internal_error(res, error.to_string()),
    }
}

/// Clear the live conversation context of one sender.
///
/// The runtime cache holds the current window only; finished turns were already archived in
/// the relational database, so dropping the cache and the process turn log makes the view show
/// them under history instead of as current context.
#[handler]
pub async fn clear_service_chat_context(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let service_id = req.param::<String>("service_id").unwrap_or_default();
    let sender_id = req
        .query::<String>("sender_id")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let Some(sender_id) = sender_id else {
        return render_bad_request(res, "sender_id is required".into());
    };
    let Some(cache) = zihuan_core::qq_context::qq_chat_history_cache(&service_id) else {
        return render_bad_request(
            res,
            "Service is not running; no live context is available".into(),
        );
    };
    let operation = cache.operation_lock(&sender_id);
    let Ok(_operation) = operation.try_lock() else {
        return render_bad_request(res, "cannot clear context while a turn is running".into());
    };
    // Clears the conversation history and the preprompt transcript of this sender, the same
    // reset the QQ runtime performs when the user starts a new conversation.
    if let Err(error) = zihuan_ims_service::qq_chat::clear_history(&cache, &sender_id) {
        return render_internal_error(res, error.to_string());
    }
    res.render(Json(json!({ "cleared": true })));
}

#[derive(Serialize)]
struct ServiceChatTurnListResponse {
    total: i64,
    page: u64,
    page_size: u64,
    items: Vec<TurnSummary>,
}

/// What the conversation finder's search box holds: either fuzzy text over the turn contents or
/// a time point to jump to.
enum TurnQueryKind {
    Text(String),
    Time(String),
}

/// Classify the finder query: a leading full date (`2026-10-17 …`), a bare year or a clock time
/// (`23:49`) reads as a time point; anything else is fuzzy text.
fn classify_turn_query(raw: &str) -> TurnQueryKind {
    let trimmed = raw.trim();
    let normalized = trimmed.replace('/', "-").replace('.', "-").replace('T', " ");
    let bytes = normalized.as_bytes();
    let date_shaped = (bytes.len() == 4 && bytes.iter().all(u8::is_ascii_digit))
        || (bytes.len() >= 5 && bytes[..4].iter().all(u8::is_ascii_digit) && bytes[4] == b'-');
    let clock_shaped = !normalized.is_empty()
        && normalized.contains(':')
        && normalized.chars().all(|c| c.is_ascii_digit() || c == ':' || c == ' ');
    if date_shaped || clock_shaped {
        TurnQueryKind::Time(normalized)
    } else {
        TurnQueryKind::Text(trimmed.to_string())
    }
}

/// Paged, searched listing of one sender's archived conversation turns, newest first. Powers the
/// data explorer's conversation finder: the query is either fuzzy text over the user input and
/// the bot reply, or a time point to jump to. Without a relational database nothing is archived,
/// which surfaces as an empty list rather than an error.
#[handler]
pub async fn query_service_chat_turns(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let service_id = req.param::<String>("service_id").unwrap_or_default();
    let sender_id = req
        .query::<String>("sender_id")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let Some(sender_id) = sender_id else {
        return render_bad_request(res, "sender_id is required".into());
    };
    let raw_query = req
        .query::<String>("query")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let page = req.query::<u64>("page").unwrap_or(1).max(1);
    let page_size = req.query::<u64>("page_size").unwrap_or(20).clamp(1, 100);
    let (text_query, time_query) = match raw_query.as_deref().map(classify_turn_query) {
        Some(TurnQueryKind::Text(text)) => (Some(text), None),
        Some(TurnQueryKind::Time(time)) => (None, Some(time)),
        None => (None, None),
    };
    let Ok(connection) = resolve_agent_rdb_connection(&service_id).await else {
        return res.render(Json(ServiceChatTurnListResponse {
            total: 0,
            page,
            page_size,
            items: Vec::new(),
        }));
    };
    let offset = ((page - 1) * page_size) as i64;
    match zihuan_ims_service::qq_chat::query_archived_context_turns(
        &connection,
        &service_id,
        &sender_id,
        text_query.as_deref(),
        time_query.as_deref(),
        offset,
        page_size as i64,
    ) {
        Ok((items, total)) => {
            res.render(Json(ServiceChatTurnListResponse { total, page, page_size, items }))
        }
        Err(error) => render_internal_error(res, error.to_string()),
    }
}

/// Delete one conversation turn record: the process turn log entry and the archived row. The
/// live model context window is not touched — dropping that is what "清除上下文" is for.
#[handler]
pub async fn delete_service_chat_turn(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let service_id = req.param::<String>("service_id").unwrap_or_default();
    let sender_id = req
        .query::<String>("sender_id")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let turn_id = req
        .query::<String>("turn_id")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let (Some(sender_id), Some(turn_id)) = (sender_id, turn_id) else {
        return render_bad_request(res, "sender_id and turn_id are required".into());
    };
    let operation = zihuan_core::qq_context::qq_chat_history_cache(&service_id)
        .map(|cache| cache.operation_lock(&sender_id));
    let _operation = match operation.as_ref().map(|operation| operation.try_lock()) {
        Some(Ok(guard)) => Some(guard),
        Some(Err(_)) => {
            return render_bad_request(
                res,
                "cannot delete a turn while this conversation is running".into(),
            )
        }
        None => None,
    };
    if let Ok(connection) = resolve_agent_rdb_connection(&service_id).await {
        if let Err(error) = zihuan_ims_service::qq_chat::delete_archived_context_turn(
            &connection,
            &service_id,
            &sender_id,
            &turn_id,
        ) {
            return render_internal_error(res, error.to_string());
        }
    }
    res.render(Json(json!({ "deleted": true })));
}

/// Streams one cached media object from object storage so the WebUI can
/// preview images whose `rustfs_path` is not directly reachable.
#[handler]
pub async fn serve_media_image(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let Some(object_key) = req
        .query::<String>("path")
        .map(|value| value.trim().trim_start_matches('/').to_string())
        .filter(|value| !value.is_empty() && !value.contains(".."))
    else {
        return render_bad_request(res, "path is required".into());
    };
    // Prefer the connection the caller names: the preview URL was built from the service that
    // cached the object, so it points at the bucket that actually holds it.
    let storage = match req
        .query::<String>("connection_id")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        Some(connection_id) => {
            match resource_resolver::build_s3_ref(Some(&connection_id), &[]).await {
                Ok(Some(storage)) => storage,
                Ok(None) => return render_not_found(res, "object storage connection not found"),
                Err(error) => return render_internal_error(res, error.to_string()),
            }
        }
        None => match ObjectStorageConfig::from_env() {
            Some(storage) => storage.into_inner(),
            None => return render_internal_error(res, "object storage is not configured"),
        },
    };
    let bytes = match storage.as_ref().get_object_bytes(&object_key).await {
        Ok(bytes) => bytes,
        Err(error) => {
            log::warn!("[explorer] failed to load media object '{}': {}", object_key, error);
            return render_not_found(res, "media object not found");
        }
    };
    let content_type = req
        .query::<String>("mime_type")
        .and_then(|value| supported_image_content_type(&value).map(ToOwned::to_owned))
        .or_else(|| image_content_type_from_bytes(&bytes).map(ToOwned::to_owned))
        .unwrap_or_else(|| content_type_from_url(&object_key).to_string());
    res.headers_mut()
        .insert(salvo::http::header::CONTENT_TYPE, content_type.parse().unwrap());
    res.write_body(bytes).ok();
}

async fn library_rdb(id: &str) -> zihuan_core::error::Result<RelationalDbConnection> {
    build_relational_db_connection_for_connection(id, &load_connections()?).await
}

fn explorer_store(
    req: &Request,
    service_id: &str,
) -> zihuan_core::error::Result<(
    Option<String>,
    Option<String>,
    Vec<zihuan_core::storage::ConnectionConfig>,
    Option<zihuan_core::role::service_config::RoleServiceConfig>,
)> {
    if let Some(id) = req.param::<String>("library_id") {
        let owner = load_role_services()?.into_iter().find(|agent| {
            zihuan_service::role::retrieval_store_config(agent).0.as_ref() == Some(&id)
        });
        let embedding = owner
            .as_ref()
            .and_then(|agent| zihuan_service::role::retrieval_store_config(agent).1);
        return Ok((Some(id), embedding, load_connections()?, owner));
    }
    let (agent, connections) = load_service_and_connections(service_id)?;
    let (id, embedding) = zihuan_service::role::retrieval_store_config(&agent);
    Ok((id, embedding, connections, Some(agent)))
}

#[handler]
pub async fn library_stats(req: &mut Request, res: &mut Response, _depot: &mut Depot) {
    let id = req.param::<String>("library_id").unwrap_or_default();
    let kind = req.query::<String>("kind").unwrap_or_default();
    let result = match kind.as_str() {
        "messages" => message_statistics(&id).await,
        "contexts" => context_statistics(&id).await,
        "memories" if id == "__local_markdown__" => {
            match tokio::task::spawn_blocking(local_memory_statistics).await {
                Ok(result) => result,
                Err(error) => return render_internal_error(res, error),
            }
        }
        "images" | "memories" => {
            match tokio::task::spawn_blocking(move || retrieval_statistics(&id, kind == "images"))
                .await
            {
                Ok(result) => result,
                Err(error) => return render_internal_error(res, error),
            }
        }
        _ => return render_bad_request(res, "Invalid library kind".into()),
    };
    match result {
        Ok(stats) => res.render(Json(stats)),
        Err(error) => render_internal_error(res, error),
    }
}

fn local_memory_statistics() -> zihuan_core::error::Result<Value> {
    use zihuan_core::storage::{LocalMemoryStore, MemoryCategory};
    let store = LocalMemoryStore::in_app_data_dir();
    let mut counts = Vec::new();
    let mut latest = None;
    for category in [MemoryCategory::Person, MemoryCategory::Concept, MemoryCategory::Behavioral] {
        let records = store.list_category(category, None, usize::MAX)?;
        counts.push(records.len());
        latest = latest.max(records.first().map(|hit| hit.record.updated_at().to_owned()));
    }
    Ok(json!({"total": counts.iter().sum::<usize>(), "counts": counts, "latest": latest}))
}

async fn context_statistics(id: &str) -> zihuan_core::error::Result<Value> {
    let connection = resolve_agent_rdb_connection(id).await?;
    let (users, total) =
        zihuan_core::storage::context_store::sessions(&connection, id, 0, 1, None).await?;
    let latest = users.first().and_then(|user| user.last_time.as_deref());
    let since = (chrono::Utc::now().date_naive() - chrono::Duration::days(89)).to_string();
    macro_rules! fetch_turns {
        ($config:expr) => {{
            let pool = $config.pool.as_ref().ok_or_else(|| zihuan_core::string_error!("Database unavailable"))?;
            let summary = sqlx::query("SELECT COUNT(*) AS turns, CAST(COALESCE(SUM(total_tokens), 0) AS SIGNED) AS tokens FROM qq_chat_context_turn WHERE agent_id = ?")
                .bind(id).fetch_one(pool).await?;
            let rows = sqlx::query("SELECT substr(created_at, 1, 10) AS day, COUNT(*) AS cnt FROM qq_chat_context_turn WHERE agent_id = ? AND created_at >= ? GROUP BY day")
                .bind(id).bind(since).fetch_all(pool).await?;
            let mut daily = Map::new();
            for row in rows {
                daily.insert(row.try_get("day")?, json!(row.try_get::<i64, _>("cnt")?));
            }
            Ok(json!({
                "total": total,
                "latest": latest,
                "turns": summary.try_get::<i64, _>("turns")?,
                "tokens": summary.try_get::<i64, _>("tokens")?,
                "daily": daily
            }))
        }};
    }
    match connection {
        RelationalDbConnection::MySql(config) => fetch_turns!(config),
        RelationalDbConnection::Sqlite(config) => fetch_turns!(config),
    }
}

async fn message_statistics(id: &str) -> zihuan_core::error::Result<Value> {
    let connection = library_rdb(id).await?;
    let since = (chrono::Local::now().date_naive() - chrono::Duration::days(89)).to_string();
    macro_rules! fetch_stats {
        ($config:expr, $date:expr) => {{
            let pool = $config.pool.as_ref().ok_or_else(|| zihuan_core::string_error!("Database unavailable"))?;
            let summary = sqlx::query("SELECT COUNT(*) AS total, CAST(MAX(send_time) AS CHAR) AS latest FROM message_record")
                .fetch_one(pool).await?;
            let sql = format!("SELECT {} AS day, COUNT(*) AS cnt FROM message_record WHERE send_time >= ? GROUP BY day", $date);
            let rows = sqlx::query(&sql).bind(since).fetch_all(pool).await?;
            let mut daily = Map::new();
            for row in rows {
                daily.insert(row.try_get("day")?, json!(row.try_get::<i64, _>("cnt")?));
            }
            Ok(json!({
                "total": summary.try_get::<i64, _>("total")?,
                "latest": summary.try_get::<Option<String>, _>("latest")?,
                "daily": daily
            }))
        }};
    }
    match connection {
        RelationalDbConnection::MySql(config) => {
            fetch_stats!(config, "DATE_FORMAT(send_time, '%Y-%m-%d')")
        }
        RelationalDbConnection::Sqlite(config) => fetch_stats!(config, "substr(send_time, 1, 10)"),
    }
}

fn retrieval_statistics(id: &str, images: bool) -> zihuan_core::error::Result<Value> {
    use zihuan_core::retrieval::{RetrievalBackend, RetrievalStoreRef};
    let store = RetrievalStoreRef::resolve(id, &load_connections()?)?;
    let schemas = if images {
        vec![RetrievalSchema::ImageSemantic]
    } else {
        vec![
            RetrievalSchema::PersonMemory,
            RetrievalSchema::ConceptMemory,
            RetrievalSchema::BehavioralMemory,
        ]
    };
    let mut counts = Vec::new();
    let mut latest = None;
    for schema in schemas {
        let (count, timestamp) = match store.backend() {
            RetrievalBackend::Elasticsearch => {
                let data = store.elasticsearch(schema)?.explorer_statistics()?;
                (
                    data["hits"]["total"]["value"].as_u64(),
                    data["aggregations"]["latest"]["value_as_string"].as_str().map(String::from),
                )
            }
            RetrievalBackend::Weaviate => {
                let reference = store.weaviate(schema)?;
                let class = &reference.class_name;
                let recent = if images {
                    format!("Get {{ {class}(limit: 1, sort: [{{path: [\"_lastUpdateTimeUnix\"], order: desc}}]) {{ _additional {{ lastUpdateTimeUnix }} }} }}")
                } else {
                    format!("Get {{ {class}(limit: 1, sort: [{{path: [\"updated_at\"], order: desc}}]) {{ updated_at }} }}")
                };
                let data = reference.execute_graphql_query(&format!(
                    "{{ Aggregate {{ {class} {{ meta {{ count }} }} }} {recent} }}"
                ))?;
                let row = &data["data"]["Get"][class.as_str()][0];
                let timestamp = if images {
                    row["_additional"]["lastUpdateTimeUnix"]
                        .as_str()
                        .and_then(|value| value.parse().ok())
                        .and_then(chrono::DateTime::from_timestamp_millis)
                        .map(|time| time.to_rfc3339())
                } else {
                    row["updated_at"].as_str().map(String::from)
                };
                (
                    data["data"]["Aggregate"][class.as_str()][0]["meta"]["count"].as_u64(),
                    timestamp,
                )
            }
        };
        counts.push(count.ok_or_else(|| zihuan_core::string_error!("Missing aggregate count"))?);
        latest = latest.max(timestamp);
    }
    Ok(json!({"total": counts.iter().sum::<u64>(), "latest": latest, "counts": counts}))
}

fn load_service_and_connections(
    service_id: &str,
) -> zihuan_core::error::Result<(
    zihuan_core::role::service_config::RoleServiceConfig,
    Vec<zihuan_core::storage::ConnectionConfig>,
)> {
    let agent = load_role_services()?
        .into_iter()
        .find(|item| item.id == service_id)
        .ok_or_else(|| zihuan_core::string_error!("Service '{}' not found", service_id))?;
    Ok((agent, load_connections()?))
}

/// Context window of the service's primary model, or `None` when it cannot be resolved.
fn primary_context_limit_tokens(
    agent: &zihuan_core::role::service_config::RoleServiceConfig,
) -> Option<usize> {
    let llm_ref_id = zihuan_service::role::primary_llm_ref_id(&agent.role_service_type);
    let llm_refs = zihuan_core::config::llm_refs::load_llm_refs().ok()?;
    zihuan_core::agent::resource_resolver::resolve_llm_service_config(
        llm_ref_id.as_deref(),
        &llm_refs,
    )
    .ok()
    .map(|config| config.context_length)
    .filter(|length| *length > 0)
}

/// The backend serving one retrieval connection, or `None` when it is not a
/// retrieval store.
fn retrieval_backend_for_connection(
    connections: &[zihuan_core::storage::ConnectionConfig],
    connection_id: &str,
) -> Option<ConnectionKind> {
    let connection = resource_resolver::find_connection(connections, connection_id).ok()?;
    matches!(connection.kind, ConnectionKind::Weaviate(_) | ConnectionKind::Elasticsearch(_))
        .then(|| connection.kind.clone())
}

async fn embedding_vectors(
    model_id: Option<&str>,
    name: Option<&str>,
    description: Option<&str>,
) -> zihuan_core::error::Result<(Option<Vec<f32>>, Option<Vec<f32>>)> {
    let Some(model_id) = model_id.filter(|value| !value.is_empty()) else {
        return Ok((None, None));
    };
    if name.is_none() && description.is_none() {
        return Ok((None, None));
    }
    let model = RuntimeEmbeddingModelManager::shared()
        .get_or_create_embedding_model(model_id)
        .await?;
    let name_vector = name.map(|value| model.inference(value)).transpose()?;
    let description_vector = description.map(|value| model.inference(value)).transpose()?;
    Ok((name_vector, description_vector))
}

fn memory_items(
    hits: Vec<MemorySearchHit>,
    kind: &'static str,
    backend: &'static str,
    mutable: bool,
) -> Vec<ServiceMemoryItem> {
    hits.into_iter()
        .map(|hit| ServiceMemoryItem {
            record: hit.record,
            match_kinds: vec![kind],
            score: hit.distance,
            backend,
            mutable,
        })
        .collect()
}

/// URL the WebUI can use to preview this image: prefer the cached object
/// storage copy served by the media proxy, then the original remote source.
fn image_preview_url(
    rustfs_path: Option<&str>,
    original_source: Option<&str>,
    mime_type: Option<&str>,
    connection_id: Option<&str>,
) -> Option<String> {
    if let Some(path) = rustfs_path.map(str::trim).filter(|value| !value.is_empty()) {
        let mut url = format!("/api/explorer/media-image?path={}", pct_encode(path));
        if let Some(mime) = mime_type.and_then(supported_image_content_type) {
            url.push_str("&mime_type=");
            url.push_str(mime);
        }
        if let Some(connection_id) = connection_id.filter(|value| !value.trim().is_empty()) {
            url.push_str("&connection_id=");
            url.push_str(&pct_encode(connection_id));
        }
        return Some(url);
    }
    original_source
        .filter(|value| {
            value.starts_with("http://")
                || value.starts_with("https://")
                || value.starts_with("data:image/")
        })
        .map(ToOwned::to_owned)
}

fn image_item(
    object_id: String,
    value: &Value,
    match_kinds: Vec<&'static str>,
    score: Option<f64>,
    backend: &'static str,
    object_storage_connection_id: Option<&str>,
) -> ServiceImageItem {
    let string = |key| value.get(key).and_then(Value::as_str).map(ToOwned::to_owned);
    let rustfs_path = string("rustfs_path");
    let mime_type = string("mime_type");
    let original_source = string("original_source");
    let url = image_preview_url(
        rustfs_path.as_deref(),
        original_source.as_deref(),
        mime_type.as_deref(),
        object_storage_connection_id,
    );
    ServiceImageItem {
        object_id,
        media_id: string("media_id"),
        name: string("name"),
        description: string("description"),
        original_source,
        url,
        rustfs_path,
        mime_type,
        source: string("source"),
        match_kinds,
        score,
        backend,
    }
}

async fn resolve_agent_rdb_connection(
    agent_id: &str,
) -> zihuan_core::error::Result<zihuan_core::data_refs::RelationalDbConnection> {
    let agents = load_role_services()?;
    let agent = agents
        .into_iter()
        .find(|item| item.id == agent_id)
        .ok_or_else(|| zihuan_core::string_error!("agent '{}' not found", agent_id))?;
    let config = zihuan_service::role::qq_chat_of(&agent.role_service_type).map_err(|_| {
        zihuan_core::string_error!("agent '{}' is not a QQ Chat Agent Service", agent_id)
    })?;
    let rdb_id = config.resolved_rdb_id().ok_or_else(|| {
        zihuan_core::string_error!("QQ Chat Agent Service '{}' has no rdb_id configured", agent_id)
    })?;
    let connections = load_connections()?;
    build_relational_db_connection_for_connection(rdb_id, &connections).await
}
