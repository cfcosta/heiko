//! Translate Google's streaming steps to the shared assistant grammar.
//! Step indices on the wire need not match the local content block indices.

use std::collections::HashSet;

use serde::{
    Deserialize,
    Deserializer,
    de::{
        IgnoredAny,
        value::{Error as DeError, StrDeserializer},
    },
};
use serde_json::{Map, Value};

use crate::{
    event::{AssistantEvent, DoneReason, response::Response},
    message::{TextContent, ThinkingContent, Timestamp, ToolCall, Usage},
    retry::Class,
    sse::{JsonEvents, SseParser},
};

#[derive(Default)]
enum FieldPresence<T> {
    #[default]
    Absent,
    Present(T),
}

fn deserialize_present<'de, D, T>(
    deserializer: D,
) -> Result<FieldPresence<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(FieldPresence::Present)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum MaybeStr<'a> {
    Str(&'a str),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl Default for MaybeStr<'_> {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl<'a> MaybeStr<'a> {
    fn as_str(&self) -> Option<&'a str> {
        match self {
            Self::Str(s) => Some(s),
            Self::Other(_) => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum MaybeU64 {
    Num(u64),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl Default for MaybeU64 {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl MaybeU64 {
    fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(n) => Some(*n),
            Self::Other(_) => None,
        }
    }
}

#[derive(Deserialize, Default)]
struct WireEvent<'a> {
    #[serde(default, borrow, deserialize_with = "deserialize_present")]
    event_type: FieldPresence<MaybeStr<'a>>,
    #[serde(default, borrow, rename = "type")]
    kind: MaybeStr<'a>,
    #[serde(default, deserialize_with = "deserialize_present")]
    index: FieldPresence<MaybeU64>,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
enum WireEventKind {
    #[serde(rename = "interaction.start")]
    InteractionStart,
    #[serde(rename = "interaction.created")]
    InteractionCreated,
    #[serde(rename = "interaction.status_update")]
    InteractionStatusUpdate,
    #[serde(rename = "interaction.completed", alias = "interaction.complete")]
    InteractionCompleted,
    #[serde(rename = "step.start")]
    StepStart,
    #[serde(rename = "step.delta")]
    StepDelta,
    #[serde(rename = "step.stop")]
    StepStop,
    #[serde(rename = "error")]
    Error,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WireErrorCode<'a> {
    Str(&'a str),
    Num(u64),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl Default for WireErrorCode<'_> {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

#[derive(Deserialize, Default)]
struct WireError<'a> {
    #[serde(default, borrow)]
    status: MaybeStr<'a>,
    #[serde(default, borrow)]
    code: WireErrorCode<'a>,
    #[serde(default, borrow)]
    message: MaybeStr<'a>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WireTextPart<'a> {
    Obj {
        #[serde(default, borrow)]
        text: MaybeStr<'a>,
    },
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl Default for WireTextPart<'_> {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WireTextParts<'a> {
    List(#[serde(borrow)] Vec<WireTextPart<'a>>),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl Default for WireTextParts<'_> {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl WireTextParts<'_> {
    fn join_text(&self) -> String {
        match self {
            Self::List(parts) => parts
                .iter()
                .filter_map(|part| match part {
                    WireTextPart::Obj { text } => text.as_str(),
                    WireTextPart::Other(_) => None,
                })
                .collect(),
            Self::Other(_) => String::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum WireStep<'a> {
    #[serde(rename = "thought")]
    Thought {
        #[serde(default, borrow)]
        signature: MaybeStr<'a>,
        #[serde(default, borrow)]
        summary: WireTextParts<'a>,
    },
    #[serde(rename = "model_output")]
    ModelOutput {
        #[serde(default, borrow)]
        content: WireTextParts<'a>,
    },
    #[serde(rename = "function_call")]
    FunctionCall {
        #[serde(default, borrow)]
        id: MaybeStr<'a>,
        #[serde(default, borrow)]
        name: MaybeStr<'a>,
        #[serde(default, deserialize_with = "deserialize_present")]
        arguments: FieldPresence<Value>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WireThoughtContent<'a> {
    Str(&'a str),
    Obj {
        #[serde(default, borrow)]
        text: MaybeStr<'a>,
    },
    Parts(#[serde(borrow)] Vec<WireTextPart<'a>>),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl Default for WireThoughtContent<'_> {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl WireThoughtContent<'_> {
    fn into_text(self) -> String {
        match self {
            Self::Str(s) => s.to_owned(),
            Self::Obj { text } => text.as_str().unwrap_or_default().to_owned(),
            Self::Parts(parts) => WireTextParts::List(parts).join_text(),
            Self::Other(_) => String::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum WireDelta<'a> {
    #[serde(rename = "arguments", alias = "arguments_delta")]
    Arguments {
        #[serde(default, borrow, deserialize_with = "deserialize_present")]
        arguments: FieldPresence<MaybeStr<'a>>,
        #[serde(default, borrow)]
        text: MaybeStr<'a>,
    },
    #[serde(rename = "text")]
    Text {
        #[serde(default, borrow)]
        text: MaybeStr<'a>,
    },
    #[serde(
        rename = "thought",
        alias = "thought_summary",
        alias = "raw_thought"
    )]
    Thought {
        #[serde(default, borrow)]
        text: MaybeStr<'a>,
        #[serde(default, borrow)]
        content: WireThoughtContent<'a>,
    },
    #[serde(rename = "thought_signature")]
    ThoughtSignature {
        #[serde(default, borrow)]
        signature: MaybeStr<'a>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize, Default)]
struct WireSignatureFallback<'a> {
    #[serde(default, deserialize_with = "deserialize_present")]
    text: FieldPresence<IgnoredAny>,
    #[serde(default, borrow)]
    signature: MaybeStr<'a>,
}

#[derive(Deserialize, Default)]
struct WireInteractionStatus<'a> {
    #[serde(default, borrow)]
    status: MaybeStr<'a>,
}

#[derive(Deserialize, Default)]
struct WireUsage {
    #[serde(default)]
    total_input_tokens: MaybeU64,
    #[serde(default)]
    total_cached_tokens: MaybeU64,
    #[serde(default)]
    total_output_tokens: MaybeU64,
    #[serde(default)]
    total_thought_tokens: MaybeU64,
    #[serde(default)]
    total_tool_use_tokens: MaybeU64,
    #[serde(default)]
    total_tokens: MaybeU64,
}

// A step owns one buffer. An unobserved argument stream differs from
// one that supplied an empty (invalid) JSON fragment.
struct Block {
    index: usize,
    kind: Kind,
    fragments: Option<String>,
}

enum Kind {
    Text,
    Thinking(Option<String>),
    ToolCall {
        step_index: Option<u64>,
        id: String,
        name: String,
        initial: Option<Map<String, Value>>,
    },
}

impl Block {
    fn append(&mut self, delta: String, out: &mut Vec<AssistantEvent>) {
        self.fragments.get_or_insert_default().push_str(&delta);
        if delta.is_empty() {
            return;
        }
        let index = self.index;
        out.push(match self.kind {
            Kind::Text => AssistantEvent::TextDelta { index, delta },
            Kind::Thinking(_) => AssistantEvent::ThinkingDelta { index, delta },
            Kind::ToolCall { .. } => {
                AssistantEvent::ToolCallDelta { index, delta }
            }
        });
    }

    fn finish(self) -> AssistantEvent {
        let Self {
            index,
            kind,
            fragments,
        } = self;
        match kind {
            Kind::Text => AssistantEvent::TextEnd {
                index,
                content: TextContent {
                    text: fragments.unwrap_or_default(),
                    text_signature: None,
                },
            },
            Kind::Thinking(signature) => AssistantEvent::ThinkingEnd {
                index,
                content: ThinkingContent {
                    thinking: fragments.unwrap_or_default(),
                    thinking_signature: signature,
                    redacted: None,
                },
            },
            Kind::ToolCall {
                id, name, initial, ..
            } => {
                let (arguments, arguments_error) = match (fragments, initial) {
                    (Some(text), _) => crate::wire_json::arguments(&text),
                    (None, Some(args)) => (args, None),
                    (None, None) => (
                        Map::new(),
                        Some("Missing tool call arguments".to_owned()),
                    ),
                };
                AssistantEvent::ToolCallEnd {
                    index,
                    tool_call: ToolCall {
                        id,
                        name,
                        arguments,
                        arguments_error,
                    },
                }
            }
        }
    }
}

/// Incremental SSE parser for Google Interactions `createPerUserQuota`
/// streams. Guarantees valid [`AssistantEvent`] grammar on any byte-chunking.
pub struct InteractionsParser {
    response: Response,
    calls: HashSet<String>,
    steps: HashSet<u64>,
    active: Option<Block>,
    pending_signature: Option<String>,
    decoder: JsonEvents,
}

impl InteractionsParser {
    pub fn new(model: impl Into<String>, timestamp: Timestamp) -> Self {
        Self {
            response: Response::new(model.into(), timestamp),
            calls: HashSet::new(),
            steps: HashSet::new(),
            active: None,
            pending_signature: None,
            decoder: JsonEvents::new(),
        }
    }

    /// Feeds raw HTTP response bytes and returns all resulting events.
    #[inline]
    pub fn feed(&mut self, mut bytes: &[u8]) -> Vec<AssistantEvent> {
        let mut out = Vec::new();
        while !self.response.finished() {
            match self.decoder.next(&mut bytes) {
                Ok(Some(event)) => {
                    if let Err(reason) = self.handle_event(&event, &mut out) {
                        self.emit_error(reason, &mut out);
                    }
                }
                Ok(None) => break,
                Err(reason) => self.emit_error(reason, &mut out),
            }
        }
        out
    }

    /// EOF cannot complete an unterminated SSE event.
    pub fn finish(&mut self) -> Vec<AssistantEvent> {
        self.finish_with_reason(
            "Google Interactions stream ended before completion",
        )
    }

    fn finish_with_reason(&mut self, reason: &str) -> Vec<AssistantEvent> {
        let mut out = Vec::new();
        self.emit_error(reason, &mut out);
        out
    }

    fn emit_error(
        &mut self,
        message: impl Into<String>,
        out: &mut Vec<AssistantEvent>,
    ) {
        // An error can cut the open block. Synthesizing ToolCallEnd here
        // would make an interrupted call look complete to a steering cut.
        self.active = None;
        self.response.fail(message, Class::Fatal, out);
    }

    fn kind(&self) -> Option<&Kind> {
        self.active.as_ref().map(|block| &block.kind)
    }

    fn close_active(&mut self, out: &mut Vec<AssistantEvent>) {
        if let Some(block) = self.active.take() {
            out.push(block.finish());
        }
    }

    fn open(
        &mut self,
        mut kind: Kind,
        out: &mut Vec<AssistantEvent>,
    ) -> Result<&mut Block, &'static str> {
        self.close_active(out);
        let index = self.response.block();
        out.push(match &mut kind {
            Kind::Text => AssistantEvent::TextStart { index },
            Kind::Thinking(signature) => {
                if signature.is_none() {
                    *signature = self.pending_signature.take();
                }
                AssistantEvent::ThinkingStart { index }
            }
            Kind::ToolCall { id, name, .. } => {
                if !self.calls.insert(id.clone()) {
                    return Err("Duplicate Google function call ID");
                }
                AssistantEvent::ToolCallStart {
                    index,
                    id: id.clone(),
                    name: name.clone(),
                }
            }
        });
        Ok(self.active.insert(Block {
            index,
            kind,
            fragments: None,
        }))
    }

    fn handle_event<'a>(
        &mut self,
        event: &'a Value,
        out: &mut Vec<AssistantEvent>,
    ) -> Result<(), &'a str> {
        let wire = WireEvent::deserialize(event).unwrap_or_default();
        let kind_str = match &wire.event_type {
            FieldPresence::Present(value) => value.as_str(),
            FieldPresence::Absent => wire.kind.as_str(),
        }
        .ok_or("Missing Interactions event type")?;
        let kind = WireEventKind::deserialize(StrDeserializer::<DeError>::new(
            kind_str,
        ))
        .unwrap_or(WireEventKind::Other);
        let interaction = event.get("interaction");
        self.response.report(event, interaction, parse_usage);
        // A bare id belongs to a generation only on its own envelope.
        let id = match kind {
            WireEventKind::InteractionStart
            | WireEventKind::InteractionCreated
            | WireEventKind::InteractionCompleted => {
                interaction.unwrap_or(event).get("id")
            }
            _ => interaction.and_then(|v| v.get("id")),
        };
        self.response.bind(id, event.get("interaction_id"))?;
        self.response.accepted |= matches!(
            kind,
            WireEventKind::InteractionCreated
                | WireEventKind::InteractionStart
                | WireEventKind::InteractionStatusUpdate
                | WireEventKind::StepStart
                | WireEventKind::StepStop
        );
        self.response.start(out);
        match kind {
            WireEventKind::Error => {
                let error_val = event.get("error").unwrap_or(event);
                let error =
                    WireError::deserialize(error_val).unwrap_or_default();
                self.response.error_code =
                    error.status.as_str().map(str::to_owned).or_else(|| {
                        match error.code {
                            WireErrorCode::Str(s) => Some(s.to_owned()),
                            WireErrorCode::Num(n) => Some(n.to_string()),
                            WireErrorCode::Other(_) => None,
                        }
                    });
                return Err(error
                    .message
                    .as_str()
                    .unwrap_or("Google Interactions stream failed"));
            }
            WireEventKind::StepStart
            | WireEventKind::StepDelta
            | WireEventKind::StepStop => {
                let index = self.step_index(kind, &wire.index)?;
                match kind {
                    WireEventKind::StepStart => {
                        self.start_step(&event["step"], index, out)?
                    }
                    WireEventKind::StepDelta => {
                        self.delta(&event["delta"], out)?
                    }
                    _ => self.close_active(out),
                }
            }
            WireEventKind::InteractionCompleted => {
                self.complete(event, interaction.unwrap_or(event), out)?;
            }
            _ => {}
        }
        Ok(())
    }

    // A call must end on the same step on which it began. Older quota
    // streams omit the index consistently. A new step never ends a call.
    fn step_index(
        &mut self,
        kind: WireEventKind,
        raw_index: &FieldPresence<MaybeU64>,
    ) -> Result<Option<u64>, &'static str> {
        let starting = kind == WireEventKind::StepStart;
        if starting && matches!(self.kind(), Some(Kind::ToolCall { .. })) {
            return Err("Unfinished Google function call");
        }
        let index = match raw_index {
            FieldPresence::Absent => None,
            FieldPresence::Present(value) => {
                Some(value.as_u64().ok_or("Invalid Google step index")?)
            }
        };
        if starting && index.is_some_and(|n| !self.steps.insert(n)) {
            return Err("Repeated Google step index");
        }
        if let Some(Kind::ToolCall { step_index, .. }) = self.kind()
            && *step_index != index
        {
            return Err("Google function call changed steps");
        }
        Ok(index)
    }

    fn start_step(
        &mut self,
        step: &Value,
        index: Option<u64>,
        out: &mut Vec<AssistantEvent>,
    ) -> Result<(), &'static str> {
        if !step.is_object() {
            return Err("Malformed Interactions step");
        }
        let Ok(wire_step) = WireStep::deserialize(step) else {
            return Ok(());
        };
        match wire_step {
            WireStep::Thought { signature, summary }
                if !matches!(self.kind(), Some(Kind::Thinking(_))) =>
            {
                let sig = signature.as_str().map(str::to_owned);
                self.open(Kind::Thinking(sig), out)?
                    .append(summary.join_text(), out);
            }
            WireStep::ModelOutput { content } => {
                self.open(Kind::Text, out)?.append(content.join_text(), out);
            }
            WireStep::FunctionCall {
                id,
                name,
                arguments,
            } => {
                let id = id
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .ok_or("Missing Google function call ID")?;
                let name = name
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .ok_or("Missing Google function name")?;
                let initial = match arguments {
                    FieldPresence::Absent => None,
                    FieldPresence::Present(Value::Object(args)) => Some(args),
                    FieldPresence::Present(_) => {
                        return Err(
                            "Google function arguments must be an object",
                        );
                    }
                };
                self.open(
                    Kind::ToolCall {
                        step_index: index,
                        id,
                        name,
                        initial,
                    },
                    out,
                )?;
            }
            _ => {}
        }
        Ok(())
    }

    fn delta(
        &mut self,
        delta: &Value,
        out: &mut Vec<AssistantEvent>,
    ) -> Result<(), &'static str> {
        if !delta.is_object() {
            return Err("Malformed Interactions delta");
        }
        let call = matches!(self.kind(), Some(Kind::ToolCall { .. }));
        let wire = WireDelta::deserialize(delta).unwrap_or(WireDelta::Other);
        let fragment = match wire {
            WireDelta::Arguments { arguments, text } => {
                let text = match arguments {
                    FieldPresence::Present(value) => value.as_str(),
                    FieldPresence::Absent => text.as_str(),
                }
                .ok_or("Google argument delta must be a string")?;
                if !call {
                    return Err(
                        "Google argument delta without a function call",
                    );
                }
                text.to_owned()
            }
            _ if call => return Err("Unfinished Google function call"),
            WireDelta::Text { text } => {
                let text =
                    text.as_str().ok_or("Malformed Google text delta")?;
                if text.is_empty() {
                    return Ok(());
                }
                if !matches!(self.kind(), Some(Kind::Text)) {
                    self.open(Kind::Text, out)?;
                }
                text.to_owned()
            }
            WireDelta::Thought { text, content } => {
                let text = text
                    .as_str()
                    .map_or_else(|| content.into_text(), str::to_owned);
                if text.is_empty() {
                    return Ok(());
                }
                if !matches!(self.kind(), Some(Kind::Thinking(_))) {
                    self.open(Kind::Thinking(None), out)?;
                }
                text
            }
            WireDelta::ThoughtSignature { signature } => {
                self.record_signature(signature.as_str());
                return Ok(());
            }
            WireDelta::Other => {
                let fallback = WireSignatureFallback::deserialize(delta)
                    .unwrap_or_default();
                if matches!(fallback.text, FieldPresence::Absent) {
                    self.record_signature(fallback.signature.as_str());
                }
                return Ok(());
            }
        };
        self.active
            .as_mut()
            .expect("open block")
            .append(fragment, out);
        Ok(())
    }

    fn record_signature(&mut self, sig: Option<&str>) {
        if let Some(sig) = sig.filter(|s| !s.is_empty()) {
            let slot = match &mut self.active {
                Some(Block {
                    kind: Kind::Thinking(signature),
                    ..
                }) => signature,
                _ => &mut self.pending_signature,
            };
            *slot = Some(sig.to_owned());
        }
    }

    fn complete(
        &mut self,
        event: &Value,
        interaction: &Value,
        out: &mut Vec<AssistantEvent>,
    ) -> Result<(), &'static str> {
        let wire =
            WireInteractionStatus::deserialize(interaction).unwrap_or_default();
        let status = wire.status.as_str().unwrap_or("");
        // A truncated interaction ends with Length even mid-call.
        let reason = if status.eq_ignore_ascii_case("incomplete") {
            DoneReason::Length
        } else {
            if crate::wire_json::has_failure_details(event)
                || crate::wire_json::has_failure_details(interaction)
            {
                return Err("Successful interaction included failure details");
            }
            if matches!(self.kind(), Some(Kind::ToolCall { .. })) {
                return Err("Unfinished Google function call");
            }
            if !(status.eq_ignore_ascii_case("completed")
                || (status.eq_ignore_ascii_case("requires_action")
                    && !self.calls.is_empty()))
            {
                return Err("Unexpected Google interaction status");
            }
            DoneReason::Stop
        };
        self.close_active(out);
        self.response.done(reason, !self.calls.is_empty(), out);
        Ok(())
    }
}

impl SseParser for InteractionsParser {
    fn accepted(&self) -> bool {
        self.response.accepted
    }

    fn error_code(&self) -> Option<&str> {
        self.response.error_code.as_deref()
    }

    fn http_error_usage(&self, usage: &Value) -> Usage {
        parse_usage(usage)
    }

    #[inline]
    fn push(&mut self, bytes: &[u8]) -> Vec<AssistantEvent> {
        self.feed(bytes)
    }

    fn finish(&mut self) -> Vec<AssistantEvent> {
        Self::finish(self)
    }

    fn finish_with_error(&mut self, error: &str) -> Vec<AssistantEvent> {
        self.finish_with_reason(&format!(
            "Google Interactions stream read error: {error}"
        ))
    }
}

fn parse_usage(usage: &Value) -> Usage {
    let wire = WireUsage::deserialize(usage).unwrap_or_default();
    let prompt_tokens = wire.total_input_tokens.as_u64().unwrap_or(0);
    let cache_read = wire.total_cached_tokens.as_u64().unwrap_or(0);
    let candidates = wire.total_output_tokens.as_u64().unwrap_or(0);
    let reasoning = wire.total_thought_tokens.as_u64();
    let thought = reasoning.unwrap_or(0);
    let tool_use = wire.total_tool_use_tokens.as_u64().unwrap_or(0);
    let output = candidates.saturating_add(thought);
    let input = prompt_tokens
        .saturating_sub(cache_read)
        .saturating_add(tool_use);
    let total_tokens = wire.total_tokens.as_u64().unwrap_or_else(|| {
        prompt_tokens
            .saturating_add(output)
            .saturating_add(tool_use)
    });
    Usage {
        input,
        output,
        cache_read,
        cache_write: 0,
        reasoning,
        total_tokens,
        ..Usage::default()
    }
}
