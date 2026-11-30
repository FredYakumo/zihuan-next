use crate::data_refs::MySqlConfig;
use crate::error::{Error, Result};
use chrono::{Duration, NaiveDateTime};
use sqlx::{
    mysql::{MySqlPool, MySqlRow},
    Row,
};
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration as StdDuration;
use tokio::task::block_in_place;

const HISTORY_TIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S";
const GAP_THRESHOLD_MINUTES: i64 = 3;
const HISTORY_CHUNK_FETCH_MULTIPLIER: u32 = 8;
const MYSQL_QUERY_TIMEOUT_SECS: u64 = 30;

const USER_HISTORY_SQL: &str = r#"
    SELECT id, message_id, sender_id, sender_name, reply_to_sender_id, reply_to_sender_name, send_time, content
    FROM message_record
    WHERE sender_id = ?
    ORDER BY send_time DESC, id DESC
    LIMIT ?
    "#;

const USER_HISTORY_WITH_GROUP_SQL: &str = r#"
    SELECT id, message_id, sender_id, sender_name, reply_to_sender_id, reply_to_sender_name, send_time, content
    FROM message_record
    WHERE sender_id = ? AND group_id = ?
    ORDER BY send_time DESC, id DESC
    LIMIT ?
    "#;

const GROUP_HISTORY_SQL: &str = r#"
    SELECT id, message_id, sender_id, sender_name, reply_to_sender_id, reply_to_sender_name, send_time, content
    FROM message_record
    WHERE group_id = ?
    ORDER BY send_time DESC, id DESC
    LIMIT ?
    "#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MessageHistoryChunkRow {
    pub id: i64,
    pub message_id: String,
    pub sender_id: String,
    pub sender_name: String,
    pub reply_to_sender_id: Option<String>,
    pub reply_to_sender_name: Option<String>,
    pub send_time: NaiveDateTime,
    pub content: String,
}

/// One aggregated group/user message with its identity, time, sender, and content kept
/// separate, so programmatic consumers can render or select individual messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageHistoryRecord {
    pub message_id: String,
    pub sender_id: String,
    pub sender_name: String,
    /// Who the author addressed this message to, when it is a reply rather than a broadcast.
    pub reply_to_sender_id: Option<String>,
    pub reply_to_sender_name: Option<String>,
    pub send_time: NaiveDateTime,
    pub content: String,
}

pub(crate) fn user_history_query(group_id: Option<&str>) -> &'static str {
    if group_id.is_some() {
        USER_HISTORY_WITH_GROUP_SQL
    } else {
        USER_HISTORY_SQL
    }
}

pub(crate) fn group_history_query() -> &'static str {
    GROUP_HISTORY_SQL
}

pub(crate) fn history_query_row_limit(message_limit: u32) -> i64 {
    i64::from(message_limit.saturating_mul(HISTORY_CHUNK_FETCH_MULTIPLIER))
}

pub(crate) fn message_history_chunk_row_from_row(row: MySqlRow) -> MessageHistoryChunkRow {
    MessageHistoryChunkRow {
        id: row.get("id"),
        message_id: row.get("message_id"),
        sender_id: row.get("sender_id"),
        sender_name: row.get("sender_name"),
        reply_to_sender_id: row.get("reply_to_sender_id"),
        reply_to_sender_name: row.get("reply_to_sender_name"),
        send_time: row.get("send_time"),
        content: row.get("content"),
    }
}

pub(crate) fn aggregate_history_rows(
    rows: Vec<MessageHistoryChunkRow>,
    message_limit: usize,
) -> Vec<MessageHistoryRecord> {
    aggregate_history_rows_with_cursor(rows, message_limit).0
}

/// Aggregates chunk rows into messages and also returns the last row consumed into the
/// returned set, so a paged search can continue from it as a keyset cursor.
pub(crate) fn aggregate_history_rows_with_cursor(
    rows: Vec<MessageHistoryChunkRow>,
    message_limit: usize,
) -> (Vec<MessageHistoryRecord>, Option<MessageHistoryChunkRow>) {
    if rows.is_empty() || message_limit == 0 {
        return (Vec::new(), None);
    }

    let mut aggregated = Vec::new();
    let mut current: Option<MessageHistoryRecord> = None;
    let mut chunk_buffer = VecDeque::new();
    let mut last_consumed: Option<MessageHistoryChunkRow> = None;

    for row in rows {
        match current.as_mut() {
            Some(current_record) if current_record.message_id == row.message_id => {
                last_consumed = Some(row.clone());
                chunk_buffer.push_front(row.content);
            }
            Some(_) => {
                if let Some(mut finished) = current.take() {
                    let content = chunk_buffer.into_iter().collect::<String>();
                    finished.content = sanitize_message_content(&content);
                    aggregated.push(finished);
                    if aggregated.len() == message_limit {
                        return (aggregated, last_consumed);
                    }
                }

                last_consumed = Some(row.clone());
                chunk_buffer = VecDeque::from([row.content]);
                current = Some(MessageHistoryRecord {
                    message_id: row.message_id,
                    sender_id: row.sender_id,
                    sender_name: row.sender_name,
                    reply_to_sender_id: row.reply_to_sender_id.clone(),
                    reply_to_sender_name: row.reply_to_sender_name.clone(),
                    send_time: row.send_time,
                    content: String::new(),
                });
            }
            None => {
                last_consumed = Some(row.clone());
                chunk_buffer.push_front(row.content);
                current = Some(MessageHistoryRecord {
                    message_id: row.message_id,
                    sender_id: row.sender_id,
                    sender_name: row.sender_name,
                    reply_to_sender_id: row.reply_to_sender_id.clone(),
                    reply_to_sender_name: row.reply_to_sender_name.clone(),
                    send_time: row.send_time,
                    content: String::new(),
                });
            }
        }
    }

    if let Some(mut finished) = current {
        let content = chunk_buffer.into_iter().collect::<String>();
        finished.content = sanitize_message_content(&content);
        aggregated.push(finished);
    }

    aggregated.truncate(message_limit);
    (aggregated, last_consumed)
}

pub(crate) fn run_mysql_query<T, F>(mysql_config: &Arc<MySqlConfig>, query_fn: F) -> Result<T>
where
    F: for<'a> FnOnce(
        &'a MySqlPool,
    ) -> Pin<
        Box<dyn Future<Output = std::result::Result<T, sqlx::Error>> + Send + 'a>,
    >,
{
    let pool = mysql_config.pool.clone().ok_or_else(|| {
        crate::error::Error::ValidationError(
            "mysql_ref has no active pool — ensure the MySqlNode is connected".to_string(),
        )
    })?;

    let query_future = async {
        match tokio::time::timeout(
            StdDuration::from_secs(MYSQL_QUERY_TIMEOUT_SECS),
            query_fn(&pool),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(sqlx::Error::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("MySQL query timed out after {MYSQL_QUERY_TIMEOUT_SECS}s"),
            ))),
        }
    };
    let result = if let Some(handle) = mysql_config.runtime_handle.clone() {
        if tokio::runtime::Handle::try_current().is_ok() {
            block_in_place(|| handle.block_on(query_future))
        } else {
            handle.block_on(query_future)
        }
    } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
        block_in_place(|| handle.block_on(query_future))
    } else {
        tokio::runtime::Runtime::new()?.block_on(query_future)
    };

    Ok(result?)
}

/// Drops a legacy reply marker whose target was never recorded (`[Reply of message ID 0]`).
///
/// Older rows stored the rendered reply segment as message content, so the marker can survive
/// in history even though it identifies no recipient.
pub fn sanitize_message_content(content: &str) -> String {
    let Some(rest) = content.trim_start().strip_prefix("[Reply of message ID 0]") else {
        return content.to_string();
    };
    rest.trim_start().to_string()
}

pub(crate) fn format_history_messages(records: Vec<MessageHistoryRecord>) -> Vec<String> {
    format_history_messages_for_viewer(records, None)
}

/// Renders history for one viewer, marking the viewer's own messages and reply addressees.
///
/// `[self]` means the line was authored by the bot itself. It is a style reference only: it
/// must never be read as evidence that the current sender is the person addressed in that line.
pub fn format_history_messages_for_viewer(
    mut records: Vec<MessageHistoryRecord>,
    self_id: Option<&str>,
) -> Vec<String> {
    if records.is_empty() {
        return Vec::new();
    }

    records.reverse();

    let mut messages = Vec::with_capacity(records.len());
    let mut previous_send_time = None;

    for record in records {
        let self_prefix = match self_id {
            Some(id) if id == record.sender_id.as_str() => "[self] ",
            _ => "",
        };
        let reply_suffix = match (
            record.reply_to_sender_id.as_deref().map(str::trim).filter(|id| !id.is_empty()),
            record
                .reply_to_sender_name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty()),
        ) {
            (Some(id), Some(name)) => format!(" → {name}({id})"),
            (Some(id), None) => format!(" → {id}"),
            _ => String::new(),
        };
        let body = format!(
            "{self_prefix}{}({}){reply_suffix} 说: \"{}\"",
            record.sender_name,
            record.sender_id,
            sanitize_message_content(&record.content)
        );

        let rendered = match previous_send_time {
            None => format!("[{}] {}", record.send_time.format(HISTORY_TIME_FORMAT), body),
            Some(previous_send_time) => {
                let gap = record.send_time - previous_send_time;
                if gap >= Duration::minutes(GAP_THRESHOLD_MINUTES) {
                    format!("[间隔{}后] {}", format_gap(gap), body)
                } else {
                    body
                }
            }
        };

        previous_send_time = Some(record.send_time);
        messages.push(rendered);
    }

    messages
}

/// Filters for [`search_message_records`].
///
/// Every field except the limit is optional, so a caller may search by any combination of
/// sender, group, content keyword, and time range. `before_time`/`before_id` page backwards
/// from a previous result: they must be provided together and require
/// `sort_by_time_desc = true`, because the keyset compares against the DESC ordering.
#[derive(Debug, Clone, Default)]
pub struct MessageSearchFilters {
    pub sender_id: Option<String>,
    pub group_id: Option<String>,
    /// Substring matched against the message content.
    pub contain: Option<String>,
    pub start_time: Option<String>,
    pub end_time: Option<String>,
    /// Keyset cursor: `send_time` of the oldest message of the previous page.
    pub before_time: Option<String>,
    /// Keyset cursor: row `id` of the oldest message of the previous page.
    pub before_id: Option<i64>,
    pub sort_by_time_desc: bool,
    pub limit: u32,
}

/// One page of a filtered search over `message_record`, with the metadata a caller
/// needs to keep paging backwards through the remaining matches.
pub struct MessageSearchPage {
    /// Formatted `[time] name(id)说: content` lines, oldest first.
    pub messages: Vec<String>,
    /// Distinct messages matching the base filters, ignoring the pagination cursor.
    pub total: i64,
    /// True when messages older than this page's cursor still match the filters.
    pub has_more: bool,
    /// `send_time` of the oldest message on this page; pass it back as `before_time`.
    pub oldest_send_time: Option<String>,
    /// Row id of the oldest message on this page; pass it back as `before_id`.
    pub oldest_id: Option<i64>,
}

/// Runs one filtered search over `message_record`, returning the same formatted
/// `[time] name(id)说: content` lines the history loaders produce plus pagination
/// metadata. `before_time`/`before_id` act as a keyset cursor continuing from a
/// previous page's oldest message.
pub fn search_message_records(
    mysql: &Arc<MySqlConfig>,
    filters: MessageSearchFilters,
) -> Result<MessageSearchPage> {
    if filters.before_time.is_some() != filters.before_id.is_some() {
        return Err(Error::ValidationError(
            "before_time and before_id must be provided together as a pagination cursor"
                .to_string(),
        ));
    }
    let limit = filters.limit;
    let builder = SearchMessagesQueryBuilder {
        sender_id: filters.sender_id,
        group_id: filters.group_id,
        contain: filters.contain,
        start_time: filters.start_time,
        end_time: filters.end_time,
        before_time: filters.before_time,
        before_id: filters.before_id,
        sort_by_time_desc: filters.sort_by_time_desc,
        limit,
    };
    let (page_sql, page_params) = builder.build_page_query();
    let rows = run_mysql_query(mysql, move |pool| {
        Box::pin(async move {
            let mut query = sqlx::query(&page_sql);
            for parameter in &page_params {
                query = query.bind(parameter);
            }
            query.fetch_all(pool).await
        })
    })?;
    let (records, cursor_row) = aggregate_history_rows_with_cursor(
        rows.into_iter().map(message_history_chunk_row_from_row).collect(),
        limit as usize,
    );
    let returned_count = records.len() as i64;
    let messages = format_history_messages(records);

    let total = run_message_count_query(mysql, &builder, false)?;
    let matched = if builder.before_time.is_some() {
        run_message_count_query(mysql, &builder, true)?
    } else {
        total
    };

    Ok(MessageSearchPage {
        has_more: matched > returned_count,
        oldest_id: cursor_row.as_ref().map(|row| row.id),
        oldest_send_time: cursor_row
            .as_ref()
            .map(|row| row.send_time.format(HISTORY_TIME_FORMAT).to_string()),
        total,
        messages,
    })
}

fn run_message_count_query(
    mysql: &Arc<MySqlConfig>,
    builder: &SearchMessagesQueryBuilder,
    include_cursor: bool,
) -> Result<i64> {
    let (sql, count_params) = builder.build_count_query(include_cursor);
    let row = run_mysql_query(mysql, move |pool| {
        Box::pin(async move {
            let mut query = sqlx::query(&sql);
            for parameter in &count_params {
                query = query.bind(parameter);
            }
            query.fetch_one(pool).await
        })
    })?;
    Ok(row.try_get::<i64, _>(0).unwrap_or_default())
}

pub fn load_group_history(
    mysql: &Arc<MySqlConfig>,
    group_id: String,
    limit: u32,
) -> Result<Vec<String>> {
    Ok(format_history_messages(load_group_history_records(mysql, group_id, limit)?))
}

/// Loads a group's most recent messages as structured records, ordered newest first.
///
/// Unlike [`load_group_history`] this keeps time, sender, and message identity separate so
/// callers can select or filter individual messages instead of only rendering them.
pub fn load_group_history_records(
    mysql: &Arc<MySqlConfig>,
    group_id: String,
    limit: u32,
) -> Result<Vec<MessageHistoryRecord>> {
    let rows = run_mysql_query(mysql, move |pool| {
        Box::pin(async move {
            sqlx::query(group_history_query())
                .bind(group_id)
                .bind(history_query_row_limit(limit))
                .fetch_all(pool)
                .await
        })
    })?;
    Ok(aggregate_history_rows(
        rows.into_iter().map(message_history_chunk_row_from_row).collect(),
        limit as usize,
    ))
}

/// Read a persisted group window through either relational backend.
pub fn load_group_history_records_rdb(
    connection: &crate::data_refs::RelationalDbConnection,
    group_id: String,
    limit: u32,
) -> Result<Vec<MessageHistoryRecord>> {
    match connection {
        crate::data_refs::RelationalDbConnection::MySql(mysql) => {
            load_group_history_records(mysql, group_id, limit)
        }
        crate::data_refs::RelationalDbConnection::Sqlite(sqlite) => {
            let pool = sqlite
                .pool
                .as_ref()
                .ok_or_else(|| crate::string_error!("SQLite pool unavailable"))?;
            let rows = crate::runtime::block_async(async {
                sqlx::query(group_history_query())
                    .bind(group_id)
                    .bind(history_query_row_limit(limit))
                    .fetch_all(pool)
                    .await
            })?;
            let chunks = rows
                .into_iter()
                .map(|row| {
                    Ok(MessageHistoryChunkRow {
                        id: row.try_get("id")?,
                        message_id: row.try_get("message_id")?,
                        sender_id: row.try_get("sender_id")?,
                        sender_name: row.try_get("sender_name")?,
                        reply_to_sender_id: row.try_get("reply_to_sender_id")?,
                        reply_to_sender_name: row.try_get("reply_to_sender_name")?,
                        send_time: row.try_get("send_time")?,
                        content: row.try_get("content")?,
                    })
                })
                .collect::<std::result::Result<Vec<_>, sqlx::Error>>()?;
            Ok(aggregate_history_rows(chunks, limit as usize))
        }
    }
}

pub fn load_user_history(
    mysql: &Arc<MySqlConfig>,
    sender_id: String,
    group_id: Option<String>,
    limit: u32,
) -> Result<Vec<String>> {
    let rows = run_mysql_query(mysql, move |pool| {
        Box::pin(async move {
            if let Some(group_id) = group_id {
                sqlx::query(user_history_query(Some(&group_id)))
                    .bind(sender_id)
                    .bind(group_id)
                    .bind(history_query_row_limit(limit))
                    .fetch_all(pool)
                    .await
            } else {
                sqlx::query(user_history_query(None))
                    .bind(sender_id)
                    .bind(history_query_row_limit(limit))
                    .fetch_all(pool)
                    .await
            }
        })
    })?;
    Ok(format_history_messages(aggregate_history_rows(
        rows.into_iter().map(message_history_chunk_row_from_row).collect(),
        limit as usize,
    )))
}

pub(crate) struct SearchMessagesQueryBuilder {
    pub sender_id: Option<String>,
    pub group_id: Option<String>,
    pub contain: Option<String>,
    pub start_time: Option<String>,
    pub end_time: Option<String>,
    pub before_time: Option<String>,
    pub before_id: Option<i64>,
    pub sort_by_time_desc: bool,
    pub limit: u32,
}

impl SearchMessagesQueryBuilder {
    /// Builds the shared `WHERE` clause: the base filters plus, when `include_cursor`
    /// is set, the keyset cursor clause.
    fn where_clause(&self, include_cursor: bool) -> (String, Vec<String>) {
        let mut where_clauses = Vec::new();
        let mut params = Vec::new();

        if let Some(ref sender_id) = self.sender_id {
            where_clauses.push("sender_id = ?".to_string());
            params.push(sender_id.clone());
        }
        if let Some(ref group_id) = self.group_id {
            where_clauses.push("group_id = ?".to_string());
            params.push(group_id.clone());
        }
        if let Some(ref contain) = self.contain {
            where_clauses.push("content LIKE ?".to_string());
            params.push(format!("%{contain}%"));
        }
        if let Some(ref start_time) = self.start_time {
            where_clauses.push("send_time >= ?".to_string());
            params.push(start_time.clone());
        }
        if let Some(ref end_time) = self.end_time {
            where_clauses.push("send_time <= ?".to_string());
            params.push(end_time.clone());
        }
        if include_cursor {
            if let (Some(before_time), Some(before_id)) =
                (self.before_time.as_ref(), self.before_id)
            {
                where_clauses.push("(send_time < ? OR (send_time = ? AND id < ?))".to_string());
                params.push(before_time.to_string());
                params.push(before_time.to_string());
                params.push(before_id.to_string());
            }
        }

        let where_sql = if where_clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", where_clauses.join(" AND "))
        };

        (where_sql, params)
    }

    /// Builds the paged message query: `SELECT` plus ordering and row limit.
    pub fn build_page_query(&self) -> (String, Vec<String>) {
        let (where_sql, mut params) = self.where_clause(true);
        let order = if self.sort_by_time_desc {
            "ORDER BY send_time DESC, id DESC"
        } else {
            "ORDER BY send_time ASC, id ASC"
        };

        let sql = format!(
            "SELECT id, message_id, sender_id, sender_name, reply_to_sender_id, reply_to_sender_name, send_time, content FROM message_record {where_sql} {order} LIMIT ?"
        );
        params.push(history_query_row_limit(self.limit).to_string());

        (sql, params)
    }

    /// Builds a distinct-message count over the same filters; `include_cursor` decides
    /// whether the keyset cursor clause participates, i.e. whether the count covers the
    /// whole filtered window or only the messages at or before the cursor.
    pub fn build_count_query(&self, include_cursor: bool) -> (String, Vec<String>) {
        let (where_sql, params) = self.where_clause(include_cursor);
        (
            format!("SELECT COUNT(DISTINCT message_id) FROM message_record {where_sql}"),
            params,
        )
    }
}

fn format_gap(duration: Duration) -> String {
    let total_minutes = duration.num_minutes().max(0);
    if total_minutes < 60 {
        return format!("{total_minutes}分钟");
    }

    let total_hours = duration.num_hours().max(0);
    if total_hours < 24 {
        let minutes = total_minutes - total_hours * 60;
        return format!("{total_hours}小时{minutes}分钟");
    }

    let days = duration.num_days().max(0);
    let hours = total_hours - days * 24;
    format!("{days}天{hours}小时")
}
