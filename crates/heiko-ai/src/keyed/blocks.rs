//! Builds the blocks of an answer. At most one is open at a time.

use std::collections::HashSet;

use heiko_ai_types::providers::Rates;

use crate::{
    event::{AssistantEvent, DoneReason, response::Response},
    message::{
        TextContent,
        ThinkingContent,
        Timestamp,
        ToolCall,
        Usage,
        UsageCost,
    },
    retry::Class,
};

pub(super) enum Kind {
    Text,
    Thinking {
        signature: Option<String>,
        redacted: bool,
    },
    Call {
        id: String,
        name: String,
    },
}

impl Kind {
    pub fn thinking() -> Self {
        Self::Thinking {
            signature: None,
            redacted: false,
        }
    }
}

pub(super) struct Blocks {
    pub response: Response,
    open: Option<(usize, Kind, String)>,
    calls: HashSet<String>,
}

impl Blocks {
    pub fn new(model: String, timestamp: Timestamp) -> Self {
        Self {
            response: Response::new(model, timestamp),
            open: None,
            calls: HashSet::new(),
        }
    }

    pub fn open_kind(&mut self) -> Option<&mut Kind> {
        self.open.as_mut().map(|(_, kind, _)| kind)
    }

    pub fn start(&mut self, mut kind: Kind, out: &mut Vec<AssistantEvent>) {
        self.close(out);
        self.response.start(out);
        let index = self.response.block();
        out.push(match &mut kind {
            Kind::Text => AssistantEvent::TextStart { index },
            Kind::Thinking { .. } => AssistantEvent::ThinkingStart { index },
            Kind::Call { id, name } => {
                // Some servers number the calls of each answer from zero,
                // or send no id. Results are matched by it.
                if id.is_empty() || self.calls.contains(id.as_str()) {
                    *id = self.fresh_id(index);
                }
                self.calls.insert(id.clone());
                AssistantEvent::ToolCallStart {
                    index,
                    id: id.clone(),
                    name: name.clone(),
                }
            }
        });
        self.open = Some((index, kind, String::new()));
    }

    fn fresh_id(&self, index: usize) -> String {
        use sha2::{Digest as _, Sha256};
        let seed = format!(
            "{}\0{}\0{index}",
            self.response.id.as_deref().unwrap_or_default(),
            self.response.started(),
        );
        format!("call_{}", &hex::encode(Sha256::digest(seed))[..24])
    }

    pub fn append(&mut self, delta: &str, out: &mut Vec<AssistantEvent>) {
        let Some((index, kind, text)) = &mut self.open else {
            return;
        };
        if delta.is_empty() {
            return;
        }
        text.push_str(delta);
        let (index, delta) = (*index, delta.to_owned());
        out.push(match kind {
            Kind::Text => AssistantEvent::TextDelta { index, delta },
            Kind::Thinking { .. } => {
                AssistantEvent::ThinkingDelta { index, delta }
            }
            Kind::Call { .. } => AssistantEvent::ToolCallDelta { index, delta },
        });
    }

    pub fn close(&mut self, out: &mut Vec<AssistantEvent>) {
        let Some((index, kind, text)) = self.open.take() else {
            return;
        };
        out.push(match kind {
            Kind::Text => AssistantEvent::TextEnd {
                index,
                content: TextContent {
                    text,
                    text_signature: None,
                },
            },
            Kind::Thinking {
                signature,
                redacted,
            } => AssistantEvent::ThinkingEnd {
                index,
                content: ThinkingContent {
                    thinking: text,
                    thinking_signature: signature,
                    redacted: redacted.then_some(true),
                },
            },
            Kind::Call { id, name } => {
                // A tool without arguments often gets none at all.
                let (arguments, arguments_error) = if text.trim().is_empty() {
                    Default::default()
                } else {
                    crate::wire_json::arguments(&text)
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
        });
    }

    /// An error can cut the open block. Ending it here would make a call
    /// that was cut look complete.
    pub fn fail(
        &mut self,
        message: impl Into<String>,
        class: Class,
        out: &mut Vec<AssistantEvent>,
    ) {
        self.open = None;
        self.response.fail(message, class, out);
    }

    pub fn done(&mut self, reason: DoneReason, out: &mut Vec<AssistantEvent>) {
        self.close(out);
        self.response.done(reason, !self.calls.is_empty(), out);
    }
}

/// What `usage` costs at `rates`, in USD.
pub(super) fn priced(rates: Rates, mut usage: Usage) -> Usage {
    let cost = |rate: f64, tokens: u64| rate * tokens as f64 / 1_000_000.0;
    let Rates(input, output, cache_read, cache_write) = rates;
    let mut out = UsageCost {
        input: cost(input, usage.input),
        output: cost(output, usage.output),
        cache_read: cost(cache_read, usage.cache_read),
        cache_write: cost(cache_write, usage.cache_write),
        total: 0.0,
    };
    out.total = out.input + out.output + out.cache_read + out.cache_write;
    usage.cost = out;
    usage
}
