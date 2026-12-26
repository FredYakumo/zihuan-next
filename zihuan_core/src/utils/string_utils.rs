// String utility functions for zihuan_core

use crate::agent::utils::string_utils::is_no_reply_directive;
use crate::ims_bot_adapter::models::message::{ImageMessage, PersistedMedia, PersistedMediaSource};

/// Whether `c` may appear in an opaque IM id.
///
/// QQ ids are digits; WeChat uses `wxid_*` senders and `*@chatroom` groups.
pub fn is_im_id_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '@')
}

/// Strips leading @Bot mentions from the message text. Supports both English `@` and
/// Chinese `＠` prefixes, matching against `bot_id` and `bot_name` patterns. After removing
/// a mention, trailing punctuation separators (whitespace, commas, periods, colons, etc.)
/// are also trimmed. The loop repeats until no more mention prefixes are found, handling
/// consecutive mentions.
pub fn strip_leading_bot_mention(text: &str, bot_id: &str, bot_name: &str) -> String {
    let mut remaining = text.trim_start();
    loop {
        let mut stripped = false;

        for pattern in [bot_id, bot_name] {
            let pattern = pattern.trim();
            if pattern.is_empty() {
                continue;
            }

            for prefix in [format!("@{pattern}"), format!("＠{pattern}")] {
                if let Some(rest) = remaining.strip_prefix(&prefix) {
                    remaining = rest.trim_start_matches(|c: char| {
                        matches!(
                            c,
                            ' ' | '\t'
                                | '\n'
                                | '\r'
                                | ','
                                | '，'
                                | '。'
                                | ':'
                                | '：'
                                | '!'
                                | '！'
                                | '?'
                                | '？'
                        )
                    });
                    stripped = true;
                    break;
                }
            }

            if stripped {
                break;
            }
        }

        if !stripped {
            break;
        }
    }

    remaining.trim().to_string()
}

/// Truncates a byte slice to `max_bytes`, decoding it as lossy UTF-8. Returns the
/// rendered text and whether truncation occurred. When the input exceeds the limit, a
/// `[output truncated after N bytes]` marker is appended on a new line.
pub fn truncate_output(bytes: &[u8], max_bytes: usize) -> (String, bool) {
    if bytes.len() <= max_bytes {
        return (String::from_utf8_lossy(bytes).to_string(), false);
    }
    (
        format!(
            "{}\n[output truncated after {max_bytes} bytes]",
            String::from_utf8_lossy(&bytes[..max_bytes])
        ),
        true,
    )
}

/// Shortens a string to the specified character limit, appending "...(truncated)" if truncated.
pub fn shorten_text(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let truncated: String = text.chars().take(limit).collect();
    format!("{}...(truncated)", truncated)
}

/// Parses a tag-style value, stripping optional matching single or double quotes.
/// Returns `None` if the trimmed value is empty; otherwise returns the unquoted content.
pub fn parse_tag_value(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }

    if trimmed.len() >= 2 {
        let quoted = trimmed
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .or_else(|| trimmed.strip_prefix('\'').and_then(|value| value.strip_suffix('\'')));
        if let Some(value) = quoted {
            let inner = value.trim();
            if !inner.is_empty() {
                return Some(inner.to_string());
            }
        }
    }

    Some(trimmed.to_string())
}

use serde_json::Value;

/// Extracts an optional owned `String` from a `serde_json::Value` map by key.
/// Returns `None` if the key is missing, the value is not a string, or the string
/// is empty/blank.
pub fn extract_string_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(ToOwned::to_owned)
}

pub fn optional_non_empty_string(value: Option<&str>) -> Option<String> {
    value.map(str::trim).filter(|value| !value.is_empty()).map(ToOwned::to_owned)
}

pub fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

pub fn is_cjk(character: char) -> bool {
    matches!(character, '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}')
}

pub fn normalize_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn trim_lowercase(value: &str) -> String {
    value.trim().to_lowercase()
}

pub fn char_count(text: &str) -> usize {
    text.chars().count()
}

pub fn data_url_base64_payload(value: &str) -> Option<&str> {
    let (_, payload) = value.split_once(',')?;
    value.contains(";base64,").then_some(payload)
}

pub fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn hex_decode(value: &str) -> Vec<u8> {
    value
        .as_bytes()
        .chunks(2)
        .filter_map(|chunk| u8::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok())
        .collect()
}

/// Parses an `@`-mention segment from a character array, extracting a sequence of
/// ASCII digits following the `@` sign. Returns the parsed digit string and the
/// index after the mention, or `None` if the segment is not followed by valid
/// boundary characters (whitespace, punctuation, or end-of-input).
pub fn parse_at_segment(chars: &[char], start: usize) -> Option<(String, usize)> {
    let mut end = start + 1;
    while end < chars.len() && chars[end].is_ascii_digit() {
        end += 1;
    }

    if end == start + 1 {
        return None;
    }

    if end < chars.len() {
        let boundary = chars[end];
        if !boundary.is_whitespace()
            && !matches!(
                boundary,
                ',' | '，' | '。' | ':' | '：' | '!' | '！' | '?' | '？' | ')' | '）' | ']' | '】'
            )
        {
            return None;
        }
    }

    Some((chars[start + 1..end].iter().collect(), end))
}

/// The bracket-protocol segments a QQ reply may carry inside `[...]`.
pub enum BracketSegment {
    /// `[no_reply]` — the model declines to reply this turn.
    NoReply,
    /// `[Image media_id=...]` — an outbound image reference.
    Image(ImageMessage),
}

/// Parses the bracket segment starting at `chars[start]` (`[`): `[no_reply]` and
/// `[Image media_id=...]` are protocol segments; any other bracketed text is plain text
/// and yields `None`, so the caller keeps scanning it into the text buffer.
pub fn parse_bracket_segment(chars: &[char], start: usize) -> Option<(BracketSegment, usize)> {
    let mut end = start + 1;
    while end < chars.len() {
        if chars[end] == ']' {
            let inner: String = chars[start + 1..end].iter().collect();
            let inner = inner.trim();
            if is_no_reply_directive(inner) {
                return Some((BracketSegment::NoReply, end + 1));
            }
            if let Some(message) = parse_bracket_message(inner) {
                return Some((BracketSegment::Image(message), end + 1));
            }
            return None;
        }
        end += 1;
    }
    None
}

/// Parses `[Image media_id=...]` / `[Image: media_id=...]` into an outbound image message.
pub fn parse_bracket_message(inner: &str) -> Option<ImageMessage> {
    let value = inner
        .strip_prefix("Image media_id=")
        .or_else(|| inner.strip_prefix("Image: media_id="))?;
    let media_id = parse_tag_value(value)?;
    Some(ImageMessage::new(PersistedMedia {
        media_id,
        source: PersistedMediaSource::Upload,
        original_source: String::new(),
        rustfs_path: String::new(),
        name: None,
        description: None,
        mime_type: None,
    }))
}

pub fn strip_html_tags(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut in_tag = false;
    let mut previous_was_whitespace = false;

    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                if !previous_was_whitespace {
                    output.push(' ');
                    previous_was_whitespace = true;
                }
            }
            _ if in_tag => {}
            _ if ch.is_whitespace() => {
                if !previous_was_whitespace {
                    output.push(' ');
                    previous_was_whitespace = true;
                }
            }
            _ => {
                output.push(ch);
                previous_was_whitespace = false;
            }
        }
    }

    output.trim().to_string()
}

// --- Large-string elision for request logging ------------------------------------------

/// Non-media strings longer than this are logged as a preview (prompts stay well below it).
const REQUEST_LOG_INLINE_STRING_MAX_CHARS: usize = 16_384;
const REQUEST_LOG_INLINE_STRING_PREVIEW_CHARS: usize = 1_024;
/// Base64 media is useless in a log and is elided down to its data-URL header.
const REQUEST_LOG_DATA_URL_PREVIEW_CHARS: usize = 64;

/// Recursively replaces oversized strings inside a `serde_json::Value` with a short preview so
/// the value can be logged without bloating the log. Data-URL media strings (base64 blobs) are
/// elided at a lower threshold than plain text. The JSON structure, keys, and small strings
/// stay intact.
pub fn elide_large_strings(value: &mut Value) {
    match value {
        Value::String(text) if text.starts_with("data:") && text.chars().count() > 1_024 => {
            let total = text.chars().count();
            let preview: String = text.chars().take(REQUEST_LOG_DATA_URL_PREVIEW_CHARS).collect();
            *text = format!("{preview}...(elided {total} chars)");
        }
        Value::String(text) if text.chars().count() > REQUEST_LOG_INLINE_STRING_MAX_CHARS => {
            let total = text.chars().count();
            let preview: String =
                text.chars().take(REQUEST_LOG_INLINE_STRING_PREVIEW_CHARS).collect();
            *text = format!("{preview}...(elided {total} chars)");
        }
        Value::Array(items) => {
            for item in items {
                elide_large_strings(item);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                elide_large_strings(item);
            }
        }
        _ => {}
    }
}
