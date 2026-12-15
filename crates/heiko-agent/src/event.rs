//! Run events: what a run reports while it works
//! (`docs/reference/agent-loop.md`, "Events").
//!
//! A run's events follow the grammar
//! `RunStart (TurnStart … TurnEnd)* RunEnd`, and nothing follows
//! `RunEnd`. Events from a child run carry `parent`, so one subscriber can
//! follow a whole workflow tree. An idle compaction
//! ([`crate::agent::Resumed::compact_idle`]) emits only what its rewrite
//! does, outside any start: plugins' charges, reports and errors, and
//! `ContextRewritten`.

use std::{sync::Arc, time::Duration};

use heiko_ai::message::{StopReason as MessageStop, Usage};
use serde_json::Value;

use crate::{
    plugin::Trigger,
    tool::{RunId, ToolOutput},
};

/// `minicbor` codecs for `Arc<T>`, `Arc<str>`, and `Option<Arc<str>>`.
pub mod cbor_arc {
    use std::sync::Arc;

    use minicbor::{Decode, Decoder, Encode, Encoder};

    pub fn encode<T, C, W: minicbor::encode::Write>(
        v: &Arc<T>,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>>
    where
        T: Encode<C>,
    {
        (**v).encode(e, ctx)
    }

    pub fn decode<'b, T, C>(
        d: &mut Decoder<'b>,
        ctx: &mut C,
    ) -> Result<Arc<T>, minicbor::decode::Error>
    where
        T: Decode<'b, C>,
    {
        T::decode(d, ctx).map(Arc::new)
    }

    pub mod str {
        use std::sync::Arc;

        use minicbor::{Decoder, Encoder};

        pub fn encode<C, W: minicbor::encode::Write>(
            v: &Arc<str>,
            e: &mut Encoder<W>,
            _ctx: &mut C,
        ) -> Result<(), minicbor::encode::Error<W::Error>> {
            e.str(v)?;
            Ok(())
        }

        pub fn decode<C>(
            d: &mut Decoder<'_>,
            _ctx: &mut C,
        ) -> Result<Arc<str>, minicbor::decode::Error> {
            Ok(Arc::from(d.str()?))
        }
    }

    pub mod opt_str {
        use std::sync::Arc;

        use minicbor::{Decoder, Encoder, data::Type};

        pub fn encode<C, W: minicbor::encode::Write>(
            v: &Option<Arc<str>>,
            e: &mut Encoder<W>,
            _ctx: &mut C,
        ) -> Result<(), minicbor::encode::Error<W::Error>> {
            match v {
                Some(s) => e.str(s)?,
                None => e.null()?,
            };
            Ok(())
        }

        pub fn decode<C>(
            d: &mut Decoder<'_>,
            _ctx: &mut C,
        ) -> Result<Option<Arc<str>>, minicbor::decode::Error> {
            if d.datatype()? == Type::Null {
                d.null()?;
                Ok(None)
            } else {
                Ok(Some(Arc::from(d.str()?)))
            }
        }
    }
}

/// `minicbor` codec for `std::time::Duration`, encoded as a 2-element CBOR
/// array `[secs: u64, nanos: u32]`.
pub mod cbor_duration {
    use std::time::Duration;

    use minicbor::{Decoder, Encoder};

    pub fn encode<C, W: minicbor::encode::Write>(
        v: &Duration,
        e: &mut Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.array(2)?.u64(v.as_secs())?.u32(v.subsec_nanos())?;
        Ok(())
    }

    pub fn decode<C>(
        d: &mut Decoder<'_>,
        _ctx: &mut C,
    ) -> Result<Duration, minicbor::decode::Error> {
        if d.array()? != Some(2) {
            return Err(minicbor::decode::Error::message(
                "expected 2-element duration array",
            ));
        }
        let secs = d.u64()?;
        let nanos = d.u32()?;
        if nanos >= 1_000_000_000 {
            return Err(minicbor::decode::Error::message(
                "duration subsec_nanos out of range",
            ));
        }
        Ok(Duration::new(secs, nanos))
    }
}

/// Why a run ended.
#[derive(Debug, Clone, PartialEq, Eq, minicbor::Encode, minicbor::Decode)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum StopReason {
    /// The model finished.
    #[n(0)]
    Stop,
    /// A limit was reached.
    #[n(1)]
    Limit(#[n(0)] LimitKind),
    #[n(2)]
    Cancelled,
    /// The model's last response failed, or the loop could not continue.
    #[n(3)]
    Error(#[n(0)] String),
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, minicbor::Encode, minicbor::Decode,
)]
#[cbor(index_only)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum LimitKind {
    #[n(0)]
    Turns,
    #[n(1)]
    Tokens,
    #[n(2)]
    Time,
}

impl LimitKind {
    /// Every limit.
    pub const ALL: [Self; 3] = [Self::Turns, Self::Tokens, Self::Time];

    /// The limit's name, as the queue's records keep it: `turns`,
    /// `tokens` or `time`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Turns => "turns",
            Self::Tokens => "tokens",
            Self::Time => "time",
        }
    }
}

impl StopReason {
    /// The run's stop reason for a model response that ended the run.
    pub fn from_message(stop: MessageStop, error: Option<&str>) -> Self {
        match stop {
            MessageStop::Aborted => Self::Cancelled,
            MessageStop::Error => {
                Self::Error(error.unwrap_or("model error").to_owned())
            }
            _ => Self::Stop,
        }
    }
}

#[derive(Debug, Clone, PartialEq, minicbor::Encode, minicbor::Decode)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum RunEvent {
    #[n(0)]
    RunStart {
        #[n(0)]
        run: RunId,
        #[n(1)]
        parent: Option<RunId>,
        #[cbor(n(2), with = "cbor_arc::str")]
        agent: Arc<str>,
        /// The parent's tool call that started the run: a sub-agent's.
        #[cbor(n(3), with = "cbor_arc::opt_str")]
        call: Option<Arc<str>>,
    },
    #[n(1)]
    TurnStart {
        #[n(0)]
        run: RunId,
        #[n(1)]
        turn: u32,
    },
    #[n(2)]
    TextDelta {
        #[n(0)]
        run: RunId,
        #[n(1)]
        parent: Option<RunId>,
        #[n(2)]
        delta: String,
    },
    #[n(3)]
    ThinkingDelta {
        #[n(0)]
        run: RunId,
        #[n(1)]
        delta: String,
    },
    #[n(4)]
    ToolCallDelta {
        #[n(0)]
        run: RunId,
        #[n(1)]
        call_id: String,
        #[n(2)]
        json_fragment: String,
    },
    /// A tool call starts. A nested call (`ToolCtx::call`) has the id
    /// of the call that made it as `parent`, and an id of its own of
    /// the form `<parent>/<n>`.
    #[n(5)]
    ToolStart {
        #[n(0)]
        run: RunId,
        #[n(1)]
        call_id: String,
        #[cbor(n(2), with = "cbor_arc::str")]
        tool: Arc<str>,
        #[cbor(n(3), with = "heiko_ai::cbor_json")]
        args: Value,
        #[n(4)]
        parent: Option<String>,
    },
    #[n(6)]
    ToolUpdate {
        #[n(0)]
        run: RunId,
        #[n(1)]
        call_id: String,
        #[cbor(n(2), with = "cbor_arc")]
        partial: Arc<ToolOutput>,
        #[n(3)]
        parent: Option<String>,
    },
    #[n(7)]
    ToolEnd {
        #[n(0)]
        run: RunId,
        #[n(1)]
        call_id: String,
        #[cbor(n(2), with = "cbor_arc")]
        output: Arc<ToolOutput>,
        #[n(3)]
        is_error: bool,
        #[n(4)]
        parent: Option<String>,
    },
    #[n(8)]
    TurnEnd {
        #[n(0)]
        run: RunId,
        #[n(1)]
        turn: u32,
        #[n(2)]
        usage: Usage,
    },
    /// A plugin rewrote the context; the next request goes in full.
    #[n(9)]
    ContextRewritten {
        #[n(0)]
        run: RunId,
        #[cbor(n(1), with = "cbor_arc::str")]
        plugin: Arc<str>,
        #[n(2)]
        tokens_before: u64,
        #[n(3)]
        tokens_after: u64,
        /// Why it was offered.
        #[n(4)]
        trigger: Trigger,
    },
    /// A response failed in a way worth retrying; attempt `attempt`
    /// starts after `delay`. Comes inside the turn it retries.
    #[n(10)]
    Retry {
        #[n(0)]
        run: RunId,
        #[n(1)]
        turn: u32,
        #[n(2)]
        attempt: u32,
        #[cbor(n(3), with = "cbor_duration")]
        delay: Duration,
        #[n(4)]
        error: String,
    },
    /// The run read a steering message (`Run::steer`): it goes to the
    /// model as the user's, and the next turn starts. Comes after the
    /// turn's `TurnEnd`.
    #[n(11)]
    Steered {
        #[n(0)]
        run: RunId,
        #[n(1)]
        text: String,
        /// The interface's request for this message, when it supplied one.
        #[n(2)]
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        request: Option<String>,
    },
    /// A plugin kept the run from stopping: `message` goes to the model
    /// as the user's, and another turn starts. Comes after the turn's
    /// `TurnEnd`.
    #[n(12)]
    Continued {
        #[n(0)]
        run: RunId,
        #[cbor(n(1), with = "cbor_arc::str")]
        plugin: Arc<str>,
        #[n(2)]
        message: String,
    },
    /// What a plugin decided, for interfaces to show and review: a
    /// blocked call, a flagged one, a held stop. `body` is the plugin's
    /// own JSON. Comes before the event it explains, such as the
    /// `ToolEnd` of a call it blocked.
    #[n(13)]
    PluginReport {
        #[n(0)]
        run: RunId,
        #[cbor(n(1), with = "cbor_arc::str")]
        plugin: Arc<str>,
        #[cbor(n(2), with = "heiko_ai::cbor_json")]
        body: Value,
    },
    /// A plugin charged usage to the run (`PluginCtx::charge`): a side
    /// request of its own, such as a decider check. It is already part of
    /// the run's totals; this says whose it is. Comes before the event
    /// that follows the charge.
    #[n(14)]
    PluginCharged {
        #[n(0)]
        run: RunId,
        #[cbor(n(1), with = "cbor_arc::str")]
        plugin: Arc<str>,
        #[n(2)]
        usage: Usage,
    },
    /// A plugin failed at a seam where failing does not end the run.
    #[n(15)]
    PluginError {
        #[n(0)]
        run: RunId,
        #[cbor(n(1), with = "cbor_arc::str")]
        plugin: Arc<str>,
        #[n(2)]
        message: String,
    },
    #[n(16)]
    RunEnd {
        #[n(0)]
        run: RunId,
        #[n(1)]
        parent: Option<RunId>,
        #[n(2)]
        stop: StopReason,
        #[n(3)]
        cost: f64,
    },
}

impl RunEvent {
    /// The run the event is about.
    pub fn run(&self) -> &RunId {
        match self {
            Self::RunStart { run, .. }
            | Self::TurnStart { run, .. }
            | Self::TextDelta { run, .. }
            | Self::ThinkingDelta { run, .. }
            | Self::ToolCallDelta { run, .. }
            | Self::ToolStart { run, .. }
            | Self::ToolUpdate { run, .. }
            | Self::ToolEnd { run, .. }
            | Self::TurnEnd { run, .. }
            | Self::ContextRewritten { run, .. }
            | Self::Retry { run, .. }
            | Self::Steered { run, .. }
            | Self::Continued { run, .. }
            | Self::PluginReport { run, .. }
            | Self::PluginCharged { run, .. }
            | Self::PluginError { run, .. }
            | Self::RunEnd { run, .. } => run,
        }
    }
}

#[cfg(all(test, feature = "serde"))]
mod tests {
    use hegel::{
        TestCase,
        generators::{self as gs, Generator as _},
    };
    use heiko_ai::message::{ImageContent, InputBlock, TextContent, UsageCost};
    use serde_json::json;

    use super::*;

    /// Text with the characters JSON escapes, and some it does not, or
    /// none at all.
    fn text(tc: &TestCase) -> String {
        tc.draw(hegel::one_of!(
            gs::just(String::new()),
            gs::text().max_size(8),
            gs::text().alphabet("a\"\\\n\u{0}/é😀").max_size(8),
        ))
    }

    fn run_id(tc: &TestCase) -> RunId {
        RunId(Arc::from(
            tc.draw(gs::sampled_from(vec!["r1", "r2", "r1/2"])),
        ))
    }

    /// Any JSON value without floats (whose text form `serde_json` may
    /// not read back to the same bits), nested a little.
    fn value(tc: &TestCase, depth: u8) -> Value {
        let kinds = if depth == 0 { 4 } else { 6 };
        match tc.draw(gs::integers::<u8>().max_value(kinds - 1)) {
            0 => Value::Null,
            1 => json!(tc.draw(gs::booleans())),
            2 => json!(tc.draw(gs::integers::<i64>())),
            3 => json!(text(tc)),
            4 => {
                let n = tc.draw(gs::integers::<usize>().max_value(3));
                Value::Array((0..n).map(|_| value(tc, depth - 1)).collect())
            }
            _ => {
                let n = tc.draw(gs::integers::<usize>().max_value(3));
                Value::Object(
                    (0..n).map(|_| (text(tc), value(tc, depth - 1))).collect(),
                )
            }
        }
    }

    /// Costs in 1/1024ths of a dollar, which print and read back exactly.
    fn usage(tc: &TestCase) -> Usage {
        let tokens = || gs::integers::<u64>().max_value(1 << 40);
        let usd = || {
            gs::integers::<u32>()
                .max_value(1 << 20)
                .map(|n| f64::from(n) / 1024.0)
        };
        Usage {
            input: tc.draw(tokens()),
            output: tc.draw(tokens()),
            cache_read: tc.draw(tokens()),
            cache_write: tc.draw(tokens()),
            reasoning: tc.draw(gs::optional(tokens())),
            total_tokens: tc.draw(tokens()),
            cost: UsageCost {
                input: tc.draw(usd()),
                output: tc.draw(usd()),
                cache_read: tc.draw(usd()),
                cache_write: tc.draw(usd()),
                total: tc.draw(usd()),
            },
        }
    }

    fn output(tc: &TestCase) -> Arc<ToolOutput> {
        let blocks = tc.draw(gs::integers::<usize>().max_value(2));
        let content = (0..blocks)
            .map(|_| {
                if tc.draw(gs::booleans()) {
                    InputBlock::Text(TextContent {
                        text: text(tc),
                        text_signature: None,
                    })
                } else {
                    InputBlock::Image(ImageContent {
                        data: "AAAA".into(),
                        mime_type: "image/png".into(),
                    })
                }
            })
            .collect();
        // Not `Some(Value::Null)`: `None` and an explicit `null` both write
        // `null`, which reads back as `None`. Telling them apart would
        // change the JSON every interface reads, so it is left as it is.
        let present =
            |tc: &TestCase| Some(value(tc, 2)).filter(|value| !value.is_null());
        let details = if tc.draw(gs::booleans()) {
            present(tc)
        } else {
            None
        };
        let structured = if tc.draw(gs::booleans()) {
            present(tc)
        } else {
            None
        };
        Arc::new(ToolOutput {
            content,
            details,
            structured,
        })
    }

    fn arc(tc: &TestCase) -> Arc<str> {
        Arc::from(text(tc))
    }

    /// One event of any kind, every field drawn.
    fn event(tc: &TestCase) -> RunEvent {
        let run = run_id(tc);
        let parent_run = || tc.draw(gs::booleans()).then(|| run_id(tc));
        let parent_call = || tc.draw(gs::booleans()).then(|| text(tc));
        let turn = || tc.draw(gs::integers::<u32>());
        match tc.draw(gs::integers::<u8>().max_value(17)) {
            0 => RunEvent::RunStart {
                run,
                parent: parent_run(),
                agent: arc(tc),
                call: tc.draw(gs::booleans()).then(|| arc(tc)),
            },
            1 => RunEvent::TurnStart { run, turn: turn() },
            2 => RunEvent::TextDelta {
                run,
                parent: parent_run(),
                delta: text(tc),
            },
            3 => RunEvent::ThinkingDelta {
                run,
                delta: text(tc),
            },
            4 => RunEvent::ToolCallDelta {
                run,
                call_id: text(tc),
                json_fragment: text(tc),
            },
            5 => RunEvent::ToolStart {
                run,
                call_id: text(tc),
                tool: arc(tc),
                args: value(tc, 2),
                parent: parent_call(),
            },
            6 => RunEvent::ToolUpdate {
                run,
                call_id: text(tc),
                partial: output(tc),
                parent: parent_call(),
            },
            7 => RunEvent::ToolEnd {
                run,
                call_id: text(tc),
                output: output(tc),
                is_error: tc.draw(gs::booleans()),
                parent: parent_call(),
            },
            8 => RunEvent::TurnEnd {
                run,
                turn: turn(),
                usage: usage(tc),
            },
            9 => RunEvent::ContextRewritten {
                run,
                plugin: arc(tc),
                tokens_before: tc.draw(gs::integers::<u64>()),
                tokens_after: tc.draw(gs::integers::<u64>()),
                trigger: [
                    Trigger::TurnEnd,
                    Trigger::Start,
                    Trigger::Overflow,
                    Trigger::Idle,
                    Trigger::Model,
                ][tc.draw(gs::integers::<usize>().max_value(4))],
            },
            10 => RunEvent::Retry {
                run,
                turn: turn(),
                attempt: turn(),
                delay: Duration::new(
                    tc.draw(gs::integers::<u64>()),
                    tc.draw(gs::integers::<u32>().max_value(999_999_999)),
                ),
                error: text(tc),
            },
            11 => RunEvent::Steered {
                run,
                text: text(tc),
                request: Some(text(tc)),
            },
            12 => RunEvent::Continued {
                run,
                plugin: arc(tc),
                message: text(tc),
            },
            13 => RunEvent::PluginReport {
                run,
                plugin: arc(tc),
                body: value(tc, 2),
            },
            14 => RunEvent::PluginCharged {
                run,
                plugin: arc(tc),
                usage: usage(tc),
            },
            15 => RunEvent::PluginError {
                run,
                plugin: arc(tc),
                message: text(tc),
            },
            _ => RunEvent::RunEnd {
                run,
                parent: parent_run(),
                stop: match tc.draw(gs::integers::<u8>().max_value(3)) {
                    0 => StopReason::Stop,
                    1 => StopReason::Cancelled,
                    2 => StopReason::Error(text(tc)),
                    _ => StopReason::Limit(
                        [LimitKind::Turns, LimitKind::Tokens, LimitKind::Time]
                            [tc.draw(gs::integers::<usize>().max_value(2))],
                    ),
                },
                cost: f64::from(tc.draw(gs::integers::<u32>())) / 1024.0,
            },
        }
    }

    /// Any event, of every kind, reads back from its JSON as it was
    /// written, so an interface across a wire (decision 0013) sees what
    /// the run emitted.
    #[hegel::test(test_cases = 500)]
    fn events_round_trip_through_json(tc: TestCase) {
        let event = event(&tc);
        let text = serde_json::to_string(&event).unwrap();
        tc.note(&text);
        assert_eq!(serde_json::from_str::<RunEvent>(&text).unwrap(), event);
    }
}
