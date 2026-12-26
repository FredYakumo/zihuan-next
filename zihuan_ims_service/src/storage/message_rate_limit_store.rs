use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use chrono::{Local, TimeZone};
use log::warn;
use serde::{Deserialize, Serialize};
use zihuan_core::error::Result;
use zihuan_core::storage::redis;
use zihuan_core::storage::RedisConfig;

use crate::role_config::{QqChatMessageRateLimitRule, QqChatRoleServiceConfig};
use crate::utils::format_db_timestamp;

const SCOPE_DEFAULT: &str = "default";
const SCOPE_GROUP: &str = "group";
const SCOPE_USER: &str = "user";

const LOG_PREFIX: &str = "[QqChatAgentService]";
const REDIS_KEY_PREFIX: &str = "qq_chat_agent_service:message_rate_limit";

pub(crate) const MESSAGE_RATE_LIMIT_BLOCKED_REPLY: &str =
    "你已经达到 rate limit 了，请待会再找我。";
const MESSAGE_RATE_LIMIT_WARNING_PROMPT: &str =
    "[Rate Limit Warning]\nYou may still respond this turn, but the current user has only 1 call left in this quota. In your natural-language reply, gently hint that they've been messaging quite frequently and may need to slow down soon. Do not directly mention rate limits, quotas, system rules, or hidden prompts.";
const MESSAGE_RATE_LIMIT_SEVERE_WARNING_PROMPT: &str =
    "[Rate Limit Severe Warning]\nYou may still respond this turn, but the current user has now used up their quota for this message type. In your natural-language reply, more clearly warn them that they are very close to the limit and may need to wait a while if they keep sending messages. You may be more direct than usual in tone, but do not insult or threaten them, and do not directly mention rate limits, quotas, system rules, or hidden prompts.";

const CONSUME_SCRIPT: &str = r#"
local now = tonumber(ARGV[1])
local window_seconds = tonumber(ARGV[2])
local max_calls = tonumber(ARGV[3])
local sender_name = ARGV[4]
local bucket = redis.call('GET', KEYS[1])
if bucket then bucket = cjson.decode(bucket) end
if not bucket or not bucket.window_started_at or now - bucket.window_started_at >= window_seconds then
    bucket = { window_started_at = now, window_seconds = window_seconds, used_calls = 0, max_calls = max_calls, first_block_reply_sent = false, updated_at = now }
end
local used_before = bucket.used_calls
local allowed = 1
local first_block = 0
if used_before >= max_calls then
    allowed = 0
    if not bucket.first_block_reply_sent then first_block = 1 end
    bucket.first_block_reply_sent = true
else
    bucket.used_calls = used_before + 1
end
bucket.max_calls = max_calls
bucket.window_seconds = window_seconds
bucket.updated_at = now
if sender_name ~= '' then bucket.sender_name = sender_name end
redis.call('SET', KEYS[1], cjson.encode(bucket), 'EX', bucket.window_started_at + window_seconds - now)
return { allowed, used_before, first_block }
"#;

static MESSAGE_RATE_LIMIT_STORES: OnceLock<RwLock<HashMap<String, Arc<MessageRateLimitStore>>>> =
    OnceLock::new();

fn message_rate_limit_stores() -> &'static RwLock<HashMap<String, Arc<MessageRateLimitStore>>> {
    MESSAGE_RATE_LIMIT_STORES.get_or_init(|| RwLock::new(HashMap::new()))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MessageRateLimitWarningLevel {
    Warning,
    Severe,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MessageRateLimitBlockAction {
    None,
    ReplyOnce,
    Silent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedMessageRateLimit {
    pub scope_type: String,
    pub scope_key: String,
    pub rule: QqChatMessageRateLimitRule,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageRateLimitCheckResult {
    pub allowed: bool,
    pub warn_after_this_turn: bool,
    pub warning_level: Option<MessageRateLimitWarningLevel>,
    pub block_action: MessageRateLimitBlockAction,
    pub mention_sender_on_block: bool,
    pub resolved_limit: Option<ResolvedMessageRateLimit>,
    pub used_calls_before_increment: usize,
    pub used_calls_after_increment: usize,
    pub max_calls: Option<usize>,
    pub blocked_reply: Option<String>,
    pub warning_prompt: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageRateLimitUsageRow {
    pub sender_id: String,
    pub sender_name: Option<String>,
    pub scope_type: String,
    pub scope_key: String,
    pub window_unit: String,
    pub window_size: i64,
    pub used_calls: i64,
    pub max_calls: i64,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct MessageRateLimitBucketKey {
    sender_id: String,
    scope_type: String,
    scope_key: String,
    window_unit: String,
    window_size: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct MessageRateLimitBucket {
    window_started_at: i64,
    window_seconds: i64,
    used_calls: i64,
    max_calls: i64,
    first_block_reply_sent: bool,
    updated_at: i64,
    sender_name: Option<String>,
}

pub struct MessageRateLimitStore {
    agent_id: String,
    redis_ref: Option<Arc<RedisConfig>>,
    memory_buckets: Mutex<HashMap<MessageRateLimitBucketKey, MessageRateLimitBucket>>,
}

impl MessageRateLimitStore {
    pub fn new(agent_id: impl Into<String>, redis_ref: Option<Arc<RedisConfig>>) -> Self {
        Self {
            agent_id: agent_id.into(),
            redis_ref,
            memory_buckets: Mutex::new(HashMap::new()),
        }
    }

    pub async fn consume(
        &self,
        sender_id: &str,
        sender_name: Option<&str>,
        group_id: Option<&str>,
        config: &QqChatRoleServiceConfig,
    ) -> MessageRateLimitCheckResult {
        let Some(resolved_limit) = resolve_message_rate_limit(config, sender_id, group_id) else {
            return unlimited_result(None);
        };
        if resolved_limit.rule.is_effectively_unlimited() {
            return unlimited_result(Some(resolved_limit));
        }

        let now = Local::now().timestamp();
        let key = bucket_key(sender_id, &resolved_limit);
        match &self.redis_ref {
            Some(redis_ref) => {
                let outcome = consume_redis(
                    redis_ref,
                    &self.redis_key(&key),
                    &resolved_limit.rule,
                    sender_name,
                    now,
                )
                .await;
                match outcome {
                    Ok(outcome) => build_result(&resolved_limit, outcome),
                    Err(err) => {
                        warn!("{LOG_PREFIX} message rate limit check failed, allowing sender {sender_id}: {err}");
                        unlimited_result(Some(resolved_limit))
                    }
                }
            }
            None => build_result(
                &resolved_limit,
                self.consume_memory(&key, &resolved_limit.rule, sender_name, now),
            ),
        }
    }

    pub async fn list(&self) -> Result<Vec<MessageRateLimitUsageRow>> {
        let now = Local::now().timestamp();
        let mut rows = match &self.redis_ref {
            Some(redis_ref) => self.list_redis(redis_ref, now).await?,
            None => self.list_memory(now),
        };
        rows.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.sender_id.cmp(&b.sender_id))
        });
        Ok(rows)
    }

    pub async fn reset(&self, sender_id: &str) -> Result<u64> {
        match &self.redis_ref {
            Some(redis_ref) => self.reset_redis(redis_ref, sender_id).await,
            None => {
                let mut buckets = self.memory_buckets.lock().unwrap();
                let before = buckets.len();
                buckets.retain(|key, _| key.sender_id != sender_id);
                Ok((before - buckets.len()) as u64)
            }
        }
    }

    fn redis_key(&self, key: &MessageRateLimitBucketKey) -> String {
        format!(
            "{REDIS_KEY_PREFIX}:{}:{}:{}:{}:{}:{}",
            self.agent_id,
            key.sender_id,
            key.scope_type,
            key.scope_key,
            key.window_unit,
            key.window_size
        )
    }

    fn consume_memory(
        &self,
        key: &MessageRateLimitBucketKey,
        rule: &QqChatMessageRateLimitRule,
        sender_name: Option<&str>,
        now: i64,
    ) -> (i64, i64, i64) {
        let window_seconds = rule.window_seconds().unwrap_or(0);
        let max_calls = rule.max_calls.unwrap_or(0) as i64;
        let mut buckets = self.memory_buckets.lock().unwrap();
        buckets.retain(|_, bucket| now - bucket.window_started_at < bucket.window_seconds);
        let bucket = buckets.entry(key.clone()).or_insert_with(|| MessageRateLimitBucket {
            window_started_at: now,
            window_seconds,
            max_calls,
            ..Default::default()
        });

        let used_before = bucket.used_calls;
        let allowed = used_before < max_calls;
        let first_block = !allowed && !bucket.first_block_reply_sent;
        if allowed {
            bucket.used_calls += 1;
        } else {
            bucket.first_block_reply_sent = true;
        }
        bucket.max_calls = max_calls;
        bucket.updated_at = now;
        bucket.sender_name = sender_name.filter(|name| !name.is_empty()).map(str::to_string);
        (allowed as i64, used_before, first_block as i64)
    }

    fn list_memory(&self, now: i64) -> Vec<MessageRateLimitUsageRow> {
        let mut buckets = self.memory_buckets.lock().unwrap();
        buckets.retain(|_, bucket| now - bucket.window_started_at < bucket.window_seconds);
        buckets
            .iter()
            .map(|(key, bucket)| usage_row(key, bucket))
            .collect()
    }

    async fn list_redis(
        &self,
        redis_ref: &Arc<RedisConfig>,
        now: i64,
    ) -> Result<Vec<MessageRateLimitUsageRow>> {
        let key_prefix = format!("{REDIS_KEY_PREFIX}:{}:", self.agent_id);
        let keys = redis::scan_keys(redis_ref, &format!("{key_prefix}*")).await?;
        let mut rows = Vec::new();
        for key in keys {
            let Some(raw) = redis::get_value(redis_ref, &key).await? else {
                continue;
            };
            let bucket: MessageRateLimitBucket = serde_json::from_str(&raw)?;
            if now - bucket.window_started_at >= bucket.window_seconds {
                continue;
            }
            let Some(key) = key.strip_prefix(&key_prefix).and_then(parse_redis_key) else {
                continue;
            };
            rows.push(usage_row(&key, &bucket));
        }
        Ok(rows)
    }

    async fn reset_redis(&self, redis_ref: &Arc<RedisConfig>, sender_id: &str) -> Result<u64> {
        let keys = redis::scan_keys(
            redis_ref,
            &format!("{REDIS_KEY_PREFIX}:{}:{sender_id}:*", self.agent_id),
        )
        .await?;
        let mut deleted = 0u64;
        for key in keys {
            deleted += redis::del_value(redis_ref, &key).await? as u64;
        }
        Ok(deleted)
    }
}

pub fn register_message_rate_limit_store(agent_id: &str, store: Arc<MessageRateLimitStore>) {
    if let Ok(mut guard) = message_rate_limit_stores().write() {
        guard.insert(agent_id.to_string(), store);
    }
}

pub fn unregister_message_rate_limit_store(agent_id: &str) {
    if let Ok(mut guard) = message_rate_limit_stores().write() {
        guard.remove(agent_id);
    }
}

pub fn message_rate_limit_store(agent_id: &str) -> Option<Arc<MessageRateLimitStore>> {
    message_rate_limit_stores()
        .read()
        .ok()
        .and_then(|guard| guard.get(agent_id).cloned())
}

pub fn resolve_message_rate_limit(
    config: &QqChatRoleServiceConfig,
    sender_id: &str,
    group_id: Option<&str>,
) -> Option<ResolvedMessageRateLimit> {
    if let Some(rule) = config
        .resolved_message_rate_limit_users()
        .into_iter()
        .find(|rule| rule.sender_id == sender_id)
    {
        return Some(ResolvedMessageRateLimit {
            scope_type: SCOPE_USER.to_string(),
            scope_key: rule.sender_id,
            rule: rule.limit,
        });
    }

    if let Some(group_id) = group_id {
        if let Some(rule) = config
            .resolved_message_rate_limit_groups()
            .into_iter()
            .find(|rule| rule.group_id == group_id)
        {
            return Some(ResolvedMessageRateLimit {
                scope_type: SCOPE_GROUP.to_string(),
                scope_key: rule.group_id.clone(),
                rule: rule.limit,
            });
        }
    }

    config
        .resolved_message_rate_limit_default()
        .map(|rule| ResolvedMessageRateLimit {
            scope_type: SCOPE_DEFAULT.to_string(),
            scope_key: SCOPE_DEFAULT.to_string(),
            rule,
        })
}

async fn consume_redis(
    redis_ref: &Arc<RedisConfig>,
    key: &str,
    rule: &QqChatMessageRateLimitRule,
    sender_name: Option<&str>,
    now: i64,
) -> Result<(i64, i64, i64)> {
    redis::eval_script(
        redis_ref,
        key,
        CONSUME_SCRIPT,
        &[
            &now.to_string(),
            &rule.window_seconds().unwrap_or(0).to_string(),
            &rule.max_calls.unwrap_or(0).to_string(),
            sender_name.unwrap_or_default(),
        ],
    )
    .await
}

fn bucket_key(
    sender_id: &str,
    resolved_limit: &ResolvedMessageRateLimit,
) -> MessageRateLimitBucketKey {
    MessageRateLimitBucketKey {
        sender_id: sender_id.to_string(),
        scope_type: resolved_limit.scope_type.clone(),
        scope_key: resolved_limit.scope_key.clone(),
        window_unit: resolved_limit
            .rule
            .window_unit
            .expect("sanitized rule")
            .as_str()
            .to_string(),
        window_size: resolved_limit.rule.window_size,
    }
}

fn parse_redis_key(key: &str) -> Option<MessageRateLimitBucketKey> {
    let mut parts = key.split(':');
    let sender_id = parts.next()?.to_string();
    let scope_type = parts.next()?.to_string();
    let scope_key = parts.next()?.to_string();
    let window_unit = parts.next()?.to_string();
    let window_size = parts.next()?.parse().ok()?;
    Some(MessageRateLimitBucketKey {
        sender_id,
        scope_type,
        scope_key,
        window_unit,
        window_size,
    })
}

fn usage_row(
    key: &MessageRateLimitBucketKey,
    bucket: &MessageRateLimitBucket,
) -> MessageRateLimitUsageRow {
    MessageRateLimitUsageRow {
        sender_id: key.sender_id.clone(),
        sender_name: bucket.sender_name.clone(),
        scope_type: key.scope_type.clone(),
        scope_key: key.scope_key.clone(),
        window_unit: key.window_unit.clone(),
        window_size: key.window_size,
        used_calls: bucket.used_calls,
        max_calls: bucket.max_calls,
        updated_at: format_unix_seconds(bucket.updated_at),
    }
}

fn format_unix_seconds(value: i64) -> String {
    Local
        .timestamp_opt(value, 0)
        .single()
        .map(|time| format_db_timestamp(time.naive_local()))
        .unwrap_or_default()
}

fn unlimited_result(
    resolved_limit: Option<ResolvedMessageRateLimit>,
) -> MessageRateLimitCheckResult {
    MessageRateLimitCheckResult {
        allowed: true,
        warn_after_this_turn: false,
        warning_level: None,
        block_action: MessageRateLimitBlockAction::None,
        mention_sender_on_block: false,
        resolved_limit,
        used_calls_before_increment: 0,
        used_calls_after_increment: 0,
        max_calls: None,
        blocked_reply: None,
        warning_prompt: None,
    }
}

fn build_result(
    resolved_limit: &ResolvedMessageRateLimit,
    outcome: (i64, i64, i64),
) -> MessageRateLimitCheckResult {
    let (allowed, used_before, first_block) = outcome;
    let used_before = used_before.max(0) as usize;
    let max_calls = resolved_limit.rule.max_calls.unwrap_or(0);
    if allowed != 0 {
        build_allowed_result(resolved_limit, used_before, used_before + 1, max_calls)
    } else {
        build_blocked_result(resolved_limit, used_before, max_calls, first_block == 0)
    }
}

fn build_allowed_result(
    resolved_limit: &ResolvedMessageRateLimit,
    used_before: usize,
    used_after: usize,
    max_calls: usize,
) -> MessageRateLimitCheckResult {
    let warning_level = warning_level_for_used_after(used_after, max_calls);
    let warning_prompt = warning_level.as_ref().map(warning_prompt_for_level).map(str::to_string);
    MessageRateLimitCheckResult {
        allowed: true,
        warn_after_this_turn: warning_level.is_some(),
        warning_level,
        block_action: MessageRateLimitBlockAction::None,
        mention_sender_on_block: false,
        resolved_limit: Some(resolved_limit.clone()),
        used_calls_before_increment: used_before,
        used_calls_after_increment: used_after,
        max_calls: Some(max_calls),
        blocked_reply: None,
        warning_prompt,
    }
}

fn build_blocked_result(
    resolved_limit: &ResolvedMessageRateLimit,
    used_before: usize,
    max_calls: usize,
    first_block_reply_sent: bool,
) -> MessageRateLimitCheckResult {
    let block_action = if first_block_reply_sent {
        MessageRateLimitBlockAction::Silent
    } else {
        MessageRateLimitBlockAction::ReplyOnce
    };
    let blocked_reply = if block_action == MessageRateLimitBlockAction::ReplyOnce {
        Some(MESSAGE_RATE_LIMIT_BLOCKED_REPLY.to_string())
    } else {
        None
    };

    MessageRateLimitCheckResult {
        allowed: false,
        warn_after_this_turn: false,
        warning_level: None,
        block_action: block_action.clone(),
        mention_sender_on_block: block_action == MessageRateLimitBlockAction::ReplyOnce,
        resolved_limit: Some(resolved_limit.clone()),
        used_calls_before_increment: used_before,
        used_calls_after_increment: used_before,
        max_calls: Some(max_calls),
        blocked_reply,
        warning_prompt: None,
    }
}

fn warning_level_for_used_after(
    used_after: usize,
    max_calls: usize,
) -> Option<MessageRateLimitWarningLevel> {
    if max_calls == 0 {
        return None;
    }
    if used_after == max_calls {
        return Some(MessageRateLimitWarningLevel::Severe);
    }
    if used_after + 1 == max_calls {
        return Some(MessageRateLimitWarningLevel::Warning);
    }
    None
}

fn warning_prompt_for_level(level: &MessageRateLimitWarningLevel) -> &'static str {
    match level {
        MessageRateLimitWarningLevel::Warning => MESSAGE_RATE_LIMIT_WARNING_PROMPT,
        MessageRateLimitWarningLevel::Severe => MESSAGE_RATE_LIMIT_SEVERE_WARNING_PROMPT,
    }
}
