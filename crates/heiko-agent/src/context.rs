//! The size of a run's context, as the loop sees it
//! (`docs/reference/compaction.md`, "Token estimate"), and whether a
//! failed response failed because its context was too long.
//!
//! The loop uses these for [`ContextView`](crate::plugin::ContextView)
//! and to offer an overflow to context plugins; plugins use them to
//! decide when to rewrite.

use heiko_ai::message::{
    AssistantBlock,
    AssistantMessage,
    InputBlock,
    Message,
    StopReason,
    Usage,
    UserContent,
};

/// Characters an image contributes to the `chars / 4` estimate (pi's
/// `ESTIMATED_IMAGE_CHARS`).
const ESTIMATED_IMAGE_CHARS: u64 = 4800;

fn text_chars(text: &str) -> u64 {
    text.chars().count() as u64
}

fn input_block_chars(block: &InputBlock) -> u64 {
    match block {
        InputBlock::Text(content) => text_chars(&content.text),
        InputBlock::Image(_) => ESTIMATED_IMAGE_CHARS,
    }
}

fn user_content_chars(content: &UserContent) -> u64 {
    match content {
        UserContent::Text(text) => text_chars(text),
        UserContent::Blocks(blocks) => {
            blocks.iter().map(input_block_chars).sum()
        }
    }
}

fn assistant_block_chars(block: &AssistantBlock) -> u64 {
    match block {
        AssistantBlock::Text(content) => text_chars(&content.text),
        AssistantBlock::Thinking(content) => text_chars(&content.thinking),
        AssistantBlock::ToolCall(call) => {
            let arguments_chars = serde_json::to_string(&call.arguments)
                .map(|json| text_chars(&json))
                .unwrap_or(0);
            text_chars(&call.name) + arguments_chars
        }
    }
}

/// Estimated token count of one message, using pi's `chars / 4`
/// heuristic (`docs/reference/compaction.md`, "Token estimate"). This
/// deliberately overestimates: it is meant to trigger compaction a
/// little early, not to be an exact tokenizer.
pub fn estimate_message_tokens(message: &Message) -> u64 {
    let chars = match message {
        Message::User(message) => user_content_chars(&message.content),
        Message::Assistant(message) => {
            message.content.iter().map(assistant_block_chars).sum()
        }
        Message::ToolResult(message) => {
            message.content.iter().map(input_block_chars).sum()
        }
    };
    chars.div_ceil(4)
}

/// Whether `usage` was actually reported (as opposed to an all-zero
/// placeholder), by pi's `calculateContextTokens(usage) > 0`: any of the
/// reported-total or the four raw counters is nonzero.
fn usage_is_reported(usage: &Usage) -> bool {
    usage.total_tokens > 0
        || usage.input > 0
        || usage.output > 0
        || usage.cache_read > 0
        || usage.cache_write > 0
}

/// The context size a response reports (pi's `calculateContextTokens`):
/// the server's total, or the sum of the four counters without one.
fn context_tokens(usage: &Usage) -> u64 {
    if usage.total_tokens > 0 {
        usage.total_tokens
    } else {
        usage.input + usage.output + usage.cache_read + usage.cache_write
    }
}

/// The anchor token count and index of the last assistant message whose
/// usage counts (`docs/reference/compaction.md`, "Token estimate", step
/// 1): not aborted, not errored, and with some usage actually reported.
fn last_usage_anchor(messages: &[Message]) -> Option<(u64, usize)> {
    messages
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, message)| {
            let Message::Assistant(assistant) = message else {
                return None;
            };
            if matches!(
                assistant.stop_reason,
                StopReason::Error | StopReason::Aborted
            ) {
                return None;
            }
            if !usage_is_reported(&assistant.usage) {
                return None;
            }
            Some((context_tokens(&assistant.usage), index))
        })
}

/// Estimated total context tokens for `messages`
/// (`docs/reference/compaction.md`, "Token estimate"): the last
/// successful assistant message's usage, plus `chars / 4` for every
/// message after it, or `chars / 4` over everything when no message has
/// reported usage yet.
pub fn estimate_context_tokens(messages: &[Message]) -> u64 {
    match last_usage_anchor(messages) {
        Some((anchor_tokens, index)) => {
            let trailing: u64 = messages[index + 1..]
                .iter()
                .map(estimate_message_tokens)
                .sum();
            anchor_tokens + trailing
        }
        None => messages.iter().map(estimate_message_tokens).sum(),
    }
}

/// Same estimate as [`estimate_context_tokens`] over `transcript` followed
/// by `turn_messages`, without allocating a combined slice.
pub(crate) fn estimate_turn_context_tokens(
    transcript: &[Message],
    turn_messages: &[Message],
) -> u64 {
    if let Some((anchor_tokens, index)) = last_usage_anchor(turn_messages) {
        let trailing: u64 = turn_messages[index + 1..]
            .iter()
            .map(estimate_message_tokens)
            .sum();
        return anchor_tokens + trailing;
    }
    if let Some((anchor_tokens, index)) = last_usage_anchor(transcript) {
        let trailing: u64 = transcript[index + 1..]
            .iter()
            .chain(turn_messages.iter())
            .map(estimate_message_tokens)
            .sum();
        return anchor_tokens + trailing;
    }
    transcript
        .iter()
        .chain(turn_messages.iter())
        .map(estimate_message_tokens)
        .sum()
}

/// Estimated context tokens after rewriting `before` into `after`,
/// starting from `tokens`.
///
/// When `after` shrinks relative to `before`:
/// - If `tokens <= size(before)`, subtracts the character-estimated
///   reduction `(tokens + size(after)).saturating_sub(size(before))`.
/// - If `tokens > size(before)` (e.g. a reported usage anchor higher
///   than the character estimate due to dense tokens or cached prompt
///   overhead), scales `tokens` proportionally
///   (`ceil(tokens * size(after) / size(before))`) so full compaction
///   does not leave phantom tokens above the context window.
///
/// Both branches meet continuously at `tokens == size(before)` (where
/// both equal `size(after)`). When `after` does not shrink, adds the
/// character-estimated growth.
pub fn estimate_tokens_after_rewrite(
    tokens: u64,
    before: &[Message],
    after: &[Message],
) -> u64 {
    let size = |messages: &[Message]| -> u64 {
        messages.iter().map(estimate_message_tokens).sum()
    };
    let before_size = size(before);
    let after_size = size(after);
    if after_size < before_size && before_size > 0 {
        let subtracted = tokens
            .saturating_add(after_size)
            .saturating_sub(before_size);
        let scaled = u128::from(tokens) * u128::from(after_size);
        let proportional =
            u64::try_from(scaled.div_ceil(u128::from(before_size)))
                .unwrap_or(u64::MAX);
        subtracted.min(proportional)
    } else {
        tokens.saturating_add(after_size.saturating_sub(before_size))
    }
}

/// Whether a failed response failed because its input did not fit the
/// model's context window (OpenAI's wordings, from pi's `overflow.ts`).
pub fn is_context_overflow(message: &AssistantMessage) -> bool {
    if message.stop_reason != StopReason::Error {
        return false;
    }
    let Some(error) = &message.error_message else {
        return false;
    };
    let error = error.to_lowercase();
    [
        "context_length_exceeded",
        "exceeds the context window",
        "maximum context length",
    ]
    .iter()
    .any(|pattern| error.contains(pattern))
}

#[cfg(test)]
mod tests {
    use heiko_ai::message::{Message, UserContent, UserMessage};

    use super::*;

    fn user(text: &str) -> Message {
        Message::User(UserMessage {
            content: UserContent::Text(text.to_owned()),
            timestamp: 0,
        })
    }

    /// Regression pin (discovered by Hegel overflow cascade model): when
    /// reported `tokens` exceeds the character estimate of `before` (e.g.
    /// provider usage includes cached prompt overhead or dense tokens),
    /// compacting `before` down to a tiny `after` must scale down
    /// proportionally rather than leaving phantom tokens above the window.
    #[test]
    fn tokens_after_rewrite_scales_down_without_phantom_tokens() {
        let before = [user(&"a".repeat(400_000)), user("tail")];
        let after = [user("summary"), user("tail")];
        let before_est: u64 = before.iter().map(estimate_message_tokens).sum();
        // Reported usage is 2x the char estimate (200k vs 100k).
        let reported = before_est * 2;
        let remaining =
            estimate_tokens_after_rewrite(reported, &before, &after);
        assert!(
            remaining < 100,
            "compacting to two short messages should leave <100 tokens, got {remaining}"
        );
        // When reported usage is lower than the char estimate, subtracting
        // the removed char estimate preserves the tighter estimate.
        let half_before = [
            user(&"first ".repeat(20_000)),
            user(&"second ".repeat(20_000)),
        ];
        let half_after = [user("summary"), user(&"second ".repeat(20_000))];
        let tight =
            estimate_tokens_after_rewrite(40_000, &half_before, &half_after);
        assert!(
            tight < 20_000,
            "tight usage anchor should drop by removed chars: {tight}"
        );
    }
}
