//! Stateless helpers for interacting with the bot adapter from application code.
//!
//! These functions replace boilerplate in node implementations that need to send messages
//! or query the adapter without going through the node-graph port system.

use crate::data_refs::RelationalDbConnection;
use crate::ims_bot_adapter::runtime::adapter::SharedBotAdapter;
use crate::ims_bot_adapter::runtime::models::event_model::{
    MessageEvent, MessageType, Sender, SenderGender,
};
use crate::ims_bot_adapter::runtime::models::message::{
    render_messages_readable, AtTargetMessage, Message, PlainTextMessage,
};
use crate::ims_bot_adapter::runtime::send_qq_message_batches::{
    send_qq_message_batches, send_qq_message_batches_with_delays, SendBatchResult,
};
use crate::ims_bot_adapter::runtime::ws_action::{
    response_message_id, response_success, ws_send_action,
};
use crate::nlp::{PunctuationSegmenter, TextSegmenter};
use crate::storage::message::record_write::persist_message_event_with_reply_target;
use crate::storage::RedisConfig;
use log::{info, warn};
use std::sync::Arc;
use tokio::task::block_in_place;

const LOG_PREFIX: &str = "[message_helpers]";
const MAX_BATCH_TEXT_CHARS: usize = 800;

#[derive(Debug, Clone, Default)]
pub struct OutboundMessagePersistence {
    pub rdb_pool: Option<RelationalDbConnection>,
    pub redis_ref: Option<Arc<RedisConfig>>,
    pub group_name: Option<String>,
    pub sender_name: Option<String>,
    /// Who this outbound message is addressed to. `None` for broadcasts and system notices.
    pub reply_to_sender_id: Option<String>,
    pub reply_to_sender_name: Option<String>,
}

impl OutboundMessagePersistence {
    /// Records the addressee of a direct reply, so history can distinguish it from a broadcast.
    pub fn with_reply_target(mut self, sender_id: &str, sender_name: &str) -> Self {
        let sender_id = sender_id.trim();
        if !sender_id.is_empty() {
            self.reply_to_sender_id = Some(sender_id.to_string());
            let sender_name = sender_name.trim();
            self.reply_to_sender_name = (!sender_name.is_empty()).then(|| sender_name.to_string());
        }
        self
    }
}

fn build_outbound_event(
    adapter: &SharedBotAdapter,
    message_id: String,
    message_type: MessageType,
    target_id: &str,
    group_name: Option<&str>,
    messages: &[Message],
    sender_name_override: Option<&str>,
) -> Option<MessageEvent> {
    let (bot_id, sender_name) = if let Ok(handle) = tokio::runtime::Handle::try_current() {
        block_in_place(|| {
            let guard = handle.block_on(adapter.lock());
            let bot_id = guard.get_bot_id().to_string();
            let profile_name = guard
                .get_bot_profile()
                .map(|profile| profile.nickname.clone())
                .unwrap_or_default();
            (bot_id, profile_name)
        })
    } else {
        let guard = adapter.blocking_lock();
        let bot_id = guard.get_bot_id().to_string();
        let profile_name = guard
            .get_bot_profile()
            .map(|profile| profile.nickname.clone())
            .unwrap_or_default();
        (bot_id, profile_name)
    };

    let sender_name = sender_name_override
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            let trimmed = sender_name.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })
        .unwrap_or_else(|| bot_id.clone());

    let group_id = (message_type == MessageType::Group).then(|| target_id.to_string());

    Some(MessageEvent {
        message_id,
        message_type,
        sender: Sender {
            user_id: bot_id.clone(),
            nickname: sender_name.clone(),
            card: sender_name,
            role: None,
            gender: SenderGender::Unknown,
        },
        message_list: messages.to_vec(),
        group_id,
        group_name: group_name.map(ToOwned::to_owned),
        is_group_message: message_type == MessageType::Group,
    })
}

fn persist_outbound_messages(
    adapter: &SharedBotAdapter,
    message_type: MessageType,
    target_id: &str,
    message_id: String,
    messages: &[Message],
    persistence: &OutboundMessagePersistence,
) {
    if message_id.is_empty() {
        return;
    }

    let Some(event) = build_outbound_event(
        adapter,
        message_id.clone(),
        message_type,
        target_id,
        persistence.group_name.as_deref(),
        messages,
        persistence.sender_name.as_deref(),
    ) else {
        return;
    };

    if let Err(error) = persist_message_event_with_reply_target(
        &event,
        persistence.rdb_pool.as_ref(),
        persistence.redis_ref.as_ref(),
        persistence.reply_to_sender_id.as_deref(),
        persistence.reply_to_sender_name.as_deref(),
    ) {
        warn!(
            "{LOG_PREFIX} Failed to persist outbound {} message {}: {}",
            message_type.as_str(),
            message_id,
            error
        );
    }
}

fn split_text_for_qq(content: &str) -> Vec<String> {
    PunctuationSegmenter.segment(content, MAX_BATCH_TEXT_CHARS)
}

fn plain_text_batches(content: &str) -> Vec<Vec<Message>> {
    split_text_for_qq(content)
        .into_iter()
        .map(|chunk| vec![Message::PlainText(PlainTextMessage { text: chunk })])
        .collect()
}

fn progress_notification_batches(
    content: &str,
    is_group: bool,
    mention_target_id: Option<&str>,
) -> Vec<Vec<Message>> {
    let mut batches = plain_text_batches(content);
    if is_group {
        if let (Some(mention_target_id), Some(first_batch)) =
            (mention_target_id, batches.first_mut())
        {
            first_batch.insert(
                0,
                Message::At(AtTargetMessage {
                    target: Some(mention_target_id.to_string()),
                }),
            );
            if let Some(Message::PlainText(first_text)) = first_batch.get_mut(1) {
                first_text.text = format!(" {}", first_text.text.trim_start());
            }
        }
    }
    batches
}

/// Return the bot's self QQ ID from a shared adapter handle.
///
/// Uses `block_in_place` so it is safe to call from inside a Tokio worker thread.
pub fn get_bot_id(adapter: &SharedBotAdapter) -> String {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        block_in_place(|| {
            let guard = handle.block_on(adapter.lock());
            guard.get_bot_id().to_string()
        })
    } else {
        adapter.blocking_lock().get_bot_id().to_string()
    }
}

/// Send a single plain-text message to a QQ friend.
pub fn send_friend_text(adapter: &SharedBotAdapter, target_id: &str, text: &str) {
    let params = serde_json::json!({
        "user_id": target_id,
        "message": [{ "type": "text", "data": { "text": text } }]
    });
    if let Err(e) = ws_send_action(adapter, "send_private_msg", params) {
        warn!("{LOG_PREFIX} Failed to send friend text to {target_id}: {e}");
    }
}

pub fn send_friend_text_with_persistence(
    adapter: &SharedBotAdapter,
    target_id: &str,
    text: &str,
    persistence: &OutboundMessagePersistence,
) {
    let params = serde_json::json!({
        "user_id": target_id,
        "message": [{ "type": "text", "data": { "text": text } }]
    });
    match ws_send_action(adapter, "send_private_msg", params) {
        Ok(response) => {
            if response_success(&response) {
                let messages =
                    vec![Message::PlainText(PlainTextMessage { text: text.to_string() })];
                persist_outbound_messages(
                    adapter,
                    MessageType::Private,
                    target_id,
                    response_message_id(&response).unwrap_or_default(),
                    &messages,
                    persistence,
                );
            }
        }
        Err(e) => {
            warn!("{LOG_PREFIX} Failed to send friend text to {target_id}: {e}");
        }
    }
}

/// Send a single plain-text message to a QQ group.
pub fn send_group_text(adapter: &SharedBotAdapter, target_id: &str, text: &str) {
    let params = serde_json::json!({
        "group_id": target_id,
        "message": [{ "type": "text", "data": { "text": text } }]
    });
    if let Err(e) = ws_send_action(adapter, "send_group_msg", params) {
        warn!("{LOG_PREFIX} Failed to send group text to {target_id}: {e}");
    }
}

pub fn send_group_text_with_persistence(
    adapter: &SharedBotAdapter,
    target_id: &str,
    text: &str,
    persistence: &OutboundMessagePersistence,
) {
    let params = serde_json::json!({
        "group_id": target_id,
        "message": [{ "type": "text", "data": { "text": text } }]
    });
    match ws_send_action(adapter, "send_group_msg", params) {
        Ok(response) => {
            if response_success(&response) {
                let messages =
                    vec![Message::PlainText(PlainTextMessage { text: text.to_string() })];
                persist_outbound_messages(
                    adapter,
                    MessageType::Group,
                    target_id,
                    response_message_id(&response).unwrap_or_default(),
                    &messages,
                    persistence,
                );
            }
        }
        Err(e) => {
            warn!("{LOG_PREFIX} Failed to send group text to {target_id}: {e}");
        }
    }
}

/// Send multiple `Vec<Message>` batches to a QQ friend.
///
/// Mirrors `SendFriendMessageBatchesNode` behaviour without requiring node wiring.
pub fn send_friend_batches(adapter: &SharedBotAdapter, target_id: &str, batches: &[Vec<Message>]) {
    let results = send_qq_message_batches(adapter, "friend", target_id, batches);
    let all_ok = results.iter().filter(|r| !r.skipped).all(|r| r.success);
    info!(
        "{LOG_PREFIX} Sent friend batches to {target_id}: all_ok={all_ok}, count={}",
        batches.len()
    );
}

pub fn send_friend_batches_with_persistence(
    adapter: &SharedBotAdapter,
    target_id: &str,
    batches: &[Vec<Message>],
    persistence: &OutboundMessagePersistence,
) {
    let results = send_qq_message_batches(adapter, "friend", target_id, batches);
    persist_successful_batches(
        adapter,
        MessageType::Private,
        target_id,
        batches,
        &results,
        persistence,
    );
    let all_ok = results.iter().filter(|r| !r.skipped).all(|r| r.success);
    info!(
        "{LOG_PREFIX} Sent friend batches to {target_id}: all_ok={all_ok}, count={}",
        batches.len()
    );
}

pub fn send_friend_batches_with_persistence_and_delays(
    adapter: &SharedBotAdapter,
    target_id: &str,
    batches: &[Vec<Message>],
    delays_ms: &[u64],
    persistence: &OutboundMessagePersistence,
) -> Vec<SendBatchResult> {
    let results = send_qq_message_batches_with_delays(
        adapter, "friend", target_id, batches, delays_ms, LOG_PREFIX,
    );
    persist_successful_batches(
        adapter,
        MessageType::Private,
        target_id,
        batches,
        &results,
        persistence,
    );
    let all_ok = results.iter().filter(|r| !r.skipped).all(|r| r.success);
    info!(
        "{LOG_PREFIX} Sent friend batches to {target_id}: all_ok={all_ok}, count={}",
        batches.len()
    );
    results
}

/// Send multiple `Vec<Message>` batches to a QQ group.
///
/// Mirrors `SendGroupMessageBatchesNode` behaviour without requiring node wiring.
pub fn send_group_batches(adapter: &SharedBotAdapter, target_id: &str, batches: &[Vec<Message>]) {
    let results = send_qq_message_batches(adapter, "group", target_id, batches);
    let all_ok = results.iter().filter(|r| !r.skipped).all(|r| r.success);
    info!(
        "{LOG_PREFIX} Sent group batches to {target_id}: all_ok={all_ok}, count={}",
        batches.len()
    );
}

pub fn send_group_batches_with_persistence(
    adapter: &SharedBotAdapter,
    target_id: &str,
    batches: &[Vec<Message>],
    persistence: &OutboundMessagePersistence,
) {
    let results = send_qq_message_batches(adapter, "group", target_id, batches);
    persist_successful_batches(
        adapter,
        MessageType::Group,
        target_id,
        batches,
        &results,
        persistence,
    );
    let all_ok = results.iter().filter(|r| !r.skipped).all(|r| r.success);
    info!(
        "{LOG_PREFIX} Sent group batches to {target_id}: all_ok={all_ok}, count={}",
        batches.len()
    );
}

pub fn send_group_batches_with_persistence_and_delays(
    adapter: &SharedBotAdapter,
    target_id: &str,
    batches: &[Vec<Message>],
    delays_ms: &[u64],
    persistence: &OutboundMessagePersistence,
) -> Vec<SendBatchResult> {
    let results = send_qq_message_batches_with_delays(
        adapter, "group", target_id, batches, delays_ms, LOG_PREFIX,
    );
    persist_successful_batches(
        adapter,
        MessageType::Group,
        target_id,
        batches,
        &results,
        persistence,
    );
    let all_ok = results.iter().filter(|r| !r.skipped).all(|r| r.success);
    info!(
        "{LOG_PREFIX} Sent group batches to {target_id}: all_ok={all_ok}, count={}",
        batches.len()
    );
    results
}

fn persist_successful_batches(
    adapter: &SharedBotAdapter,
    message_type: MessageType,
    target_id: &str,
    batches: &[Vec<Message>],
    results: &[SendBatchResult],
    persistence: &OutboundMessagePersistence,
) {
    for (batch, result) in batches.iter().zip(results.iter()) {
        if result.success && !result.skipped {
            persist_outbound_messages(
                adapter,
                message_type,
                target_id,
                result.message_id.clone(),
                batch,
                persistence,
            );
        }
    }
}

/// Send `@mention + plain_text` to a group.
///
/// Useful for sending progress notifications during tool calls (e.g. "我将搜索…").
pub fn send_group_progress_notification(
    adapter: &SharedBotAdapter,
    group_id: &str,
    mention_target_id: &str,
    content: &str,
) {
    if content.trim().is_empty() {
        return;
    }
    let batches = progress_notification_batches(content, true, Some(mention_target_id));
    let results = send_qq_message_batches(adapter, "group", group_id, &batches);
    if results.iter().filter(|result| !result.skipped).any(|result| !result.success) {
        warn!("{LOG_PREFIX} Failed to send group progress notification");
    }
}

pub fn send_group_progress_notification_with_persistence(
    adapter: &SharedBotAdapter,
    group_id: &str,
    mention_target_id: &str,
    content: &str,
    persistence: &OutboundMessagePersistence,
) {
    if content.trim().is_empty() {
        return;
    }
    let batches = progress_notification_batches(content, true, Some(mention_target_id));
    let results = send_qq_message_batches(adapter, "group", group_id, &batches);
    for (batch, result) in batches.iter().zip(results.iter()) {
        if result.success && !result.skipped {
            persist_outbound_messages(
                adapter,
                MessageType::Group,
                group_id,
                result.message_id.clone(),
                batch,
                persistence,
            );
        }
    }
    if results.iter().filter(|result| !result.skipped).any(|result| !result.success) {
        warn!("{LOG_PREFIX} Failed to send group progress notification");
    }
}

/// Send a plain-text progress notification to a friend.
///
/// No-op when `content` is blank.
pub fn send_friend_progress_notification(
    adapter: &SharedBotAdapter,
    target_id: &str,
    content: &str,
) {
    if content.trim().is_empty() {
        return;
    }
    let batches = plain_text_batches(content);
    let results = send_qq_message_batches(adapter, "friend", target_id, &batches);
    if results.iter().filter(|result| !result.skipped).any(|result| !result.success) {
        warn!("{LOG_PREFIX} Failed to send friend progress notification");
    }
}

pub fn send_friend_progress_notification_with_persistence(
    adapter: &SharedBotAdapter,
    target_id: &str,
    content: &str,
    persistence: &OutboundMessagePersistence,
) {
    if content.trim().is_empty() {
        return;
    }
    let batches = plain_text_batches(content);
    let results = send_qq_message_batches(adapter, "friend", target_id, &batches);
    for (batch, result) in batches.iter().zip(results.iter()) {
        if result.success && !result.skipped {
            persist_outbound_messages(
                adapter,
                MessageType::Private,
                target_id,
                result.message_id.clone(),
                batch,
                persistence,
            );
        }
    }
    if results.iter().filter(|result| !result.skipped).any(|result| !result.success) {
        warn!("{LOG_PREFIX} Failed to send friend progress notification");
    }
}

/// Render the message body excluding `Reply` wrapper messages.
///
/// Filters out `Message::Reply` entries and renders the remaining messages
/// as a readable text string. Returns `None` if the result is empty.
pub fn render_current_message_body(messages: &[Message]) -> Option<String> {
    let filtered: Vec<Message> = messages
        .iter()
        .filter(|message| !matches!(message, Message::Reply(_)))
        .cloned()
        .collect();
    if filtered.is_empty() {
        return None;
    }

    let rendered = render_messages_readable(&filtered);
    let trimmed = rendered.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}
