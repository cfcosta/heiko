//! What a plugin's fold reaches of a run: where to place anchors, and
//! what the run holds so far. `heiko-ui`'s run view implements it.

use heiko_agent::tool::ToolOutput;
use heiko_ai::message::InputBlock;
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod cbor_json_vec {
    use minicbor::{Decoder, Encoder, data::Type};
    use serde_json::Value;

    pub fn encode<C, W: minicbor::encode::Write>(
        v: &[Value],
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.array(v.len() as u64)?;
        for item in v {
            heiko_ai::cbor_json::encode(item, e, ctx)?;
        }
        Ok(())
    }

    pub fn decode<C>(
        d: &mut Decoder<'_>,
        ctx: &mut C,
    ) -> Result<Vec<Value>, minicbor::decode::Error> {
        let len = d.array()?;
        let mut out = Vec::with_capacity(len.unwrap_or(0) as usize);
        match len {
            Some(n) => {
                for _ in 0..n {
                    out.push(heiko_ai::cbor_json::decode(d, ctx)?);
                }
            }
            None => {
                while d.datatype()? != Type::Break {
                    out.push(heiko_ai::cbor_json::decode(d, ctx)?);
                }
                d.skip()?;
            }
        }
        Ok(out)
    }
}

/// A tool call the run made, as a fold reads it.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct CardInfo {
    #[n(0)]
    pub call_id: String,
    #[n(1)]
    pub tool: String,
    /// The arguments the model sent.
    #[cbor(n(2), with = "heiko_ai::cbor_json")]
    pub args: Value,
    /// The argument worth reading at a glance.
    #[n(3)]
    pub summary: String,
    /// Characters the call and its result take in the context.
    #[n(4)]
    pub size: usize,
    /// The turn it was made in.
    #[n(5)]
    pub turn: u32,
}

/// What a tool call sent, as its card shows it: its arguments, what it
/// reported while it ran, and its result.
///
/// A tool can call tools through the loop (`ToolCtx::call`, ADR 0018).
/// Those nested calls never reach the transcript, so they get no card of
/// their own: they fold into the card of the model's call they came
/// from, however deep, as [`Self::nested`] and [`Self::nested_marks`].
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct CallData {
    #[cbor(n(0), with = "heiko_ai::cbor_json")]
    pub args: Value,
    /// Each update's details while it ran, oldest first.
    #[cbor(n(1), with = "cbor_json_vec")]
    pub updates: Vec<Value>,
    /// The text of the latest update.
    #[n(2)]
    pub partial: Option<String>,
    /// Its result, once it ended.
    #[n(3)]
    pub result: Option<CallResult>,
    /// The calls it made while it runs, in the order they started.
    /// Live only: they come from run events, which a stored run does not
    /// keep, so [`Self::end`] empties them and a live card and a stored
    /// one hold the same thing once the call ends. A tool whose calls
    /// should outlast it lists them in its result's details, as
    /// codemode's `calls` does, and its card draws them from there.
    #[n(4)]
    #[serde(default)]
    pub nested: Vec<NestedCall>,
    /// What plugins decided about its nested calls, in the order they
    /// came. Kept once the call ends: plugins' records place them, live
    /// and in history alike.
    #[n(5)]
    #[serde(default)]
    pub nested_marks: Vec<NestedMark>,
    /// What came of the work it left going, after the call returned:
    /// its tool's plugin draws the end in the call's own row.
    #[n(6)]
    #[serde(default)]
    pub later: Option<Later>,
    /// What came of work its nested calls left going, keyed by nested
    /// call id (`<parent>/<n>`).
    #[n(7)]
    #[serde(
        default,
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    pub nested_later: std::collections::BTreeMap<String, Later>,
}

/// What came of the work a call left going, after it returned.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
pub enum Later {
    /// It ended and said this ([`LaterEnd::details`]).
    #[n(0)]
    Ended(#[cbor(n(0), with = "heiko_ai::cbor_json")] Value),
    /// It ended unseen: heiko started again since, and the work ended
    /// with the heiko before.
    #[n(1)]
    Unseen,
}

impl Later {
    /// What it said as it ended, when it was seen to end.
    pub fn ended(&self) -> Option<&Value> {
        match self {
            Self::Ended(details) => Some(details),
            Self::Unseen => None,
        }
    }
}

/// A tool call's later end: the work it started and left going, such as
/// a command it left running, ended after the call returned. Its card
/// keeps `details` ([`CallData::later`]) for the tool's plugin, live and
/// in history alike ([`Later::Ended`]), and no message of the person's
/// stands for it.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct LaterEnd {
    /// The id of the call that started the work.
    #[n(0)]
    pub call: String,
    /// What the tool's plugin reads of the end, in the shape of its
    /// result's details.
    #[cbor(n(1), with = "heiko_ai::cbor_json")]
    pub details: Value,
}

/// The most characters a nested call's text keeps: its latest update,
/// or its result. Its tool's plugin draws its row from it, as a
/// top-level call's; a script's `read` of a large file should not grow
/// the run's view by as much.
pub const NESTED_TEXT_CHARS: usize = 8_000;

/// The most bytes of JSON a nested call's result details keep; larger
/// ones are dropped, and its row says what its text does.
pub const NESTED_DETAILS_BYTES: usize = 16 * 1024;

/// `details`, when they are small enough for a nested call to keep
/// ([`NESTED_DETAILS_BYTES`]).
pub fn nested_details(details: Option<&Value>) -> Option<Value> {
    details
        .filter(|details| {
            serde_json::to_vec(details)
                .is_ok_and(|bytes| bytes.len() <= NESTED_DETAILS_BYTES)
        })
        .cloned()
}

/// A call a tool made through the loop, as its card holds it while it
/// runs.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct NestedCall {
    /// `<parent>/<n>`.
    #[n(0)]
    pub id: String,
    /// The call that made it: the card's own call, or another nested
    /// call.
    #[n(1)]
    pub parent: String,
    #[n(2)]
    pub tool: String,
    /// The arguments as the loop ran it, repaired.
    #[cbor(n(3), with = "heiko_ai::cbor_json")]
    pub args: Value,
    /// Updates it reported.
    #[n(4)]
    pub updates: usize,
    /// The text of the latest update, cut at [`NESTED_TEXT_CHARS`].
    #[n(5)]
    pub partial: Option<String>,
    /// Its result once it ended: its text blocks joined with nothing
    /// between them, as a calling tool reads a failure's text, cut at
    /// [`NESTED_TEXT_CHARS`]; its details when they are small
    /// ([`nested_details`]).
    #[n(6)]
    pub result: Option<CallResult>,
}

/// What `plugin` decided about the nested call `id`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct NestedMark {
    #[n(0)]
    pub id: String,
    #[n(1)]
    pub plugin: String,
    #[n(2)]
    pub mark: CardMark,
}

impl CallData {
    /// The nested call `id` started, made by `parent`.
    pub fn nested_start(
        &mut self,
        id: &str,
        parent: &str,
        tool: &str,
        args: &Value,
    ) {
        // One that starts after the call ended (a straggler of its
        // work) goes nowhere: the card holds what a stored one does.
        if self.result.is_some() || self.nested.iter().any(|call| call.id == id)
        {
            return;
        }
        self.nested.push(NestedCall {
            id: id.to_owned(),
            parent: parent.to_owned(),
            tool: tool.to_owned(),
            args: args.clone(),
            ..NestedCall::default()
        });
    }

    /// The nested call `id` reported `partial`.
    pub fn nested_update(&mut self, id: &str, partial: &ToolOutput) {
        if let Some(call) = self.nested.iter_mut().find(|call| call.id == id) {
            call.updates += 1;
            call.partial = Some(nested_text(partial));
        }
    }

    /// The nested call `id` ended with `output`.
    pub fn nested_end(&mut self, id: &str, output: &ToolOutput, error: bool) {
        if let Some(call) = self.nested.iter_mut().find(|call| call.id == id) {
            call.result = Some(CallResult {
                text: nested_text(output),
                details: nested_details(output.details.as_ref()),
                error,
            });
        }
    }

    /// Keeps what `plugin` decided about the nested call `id`; a later
    /// mark from the same plugin replaces it.
    pub fn mark_nested(&mut self, id: &str, plugin: &str, mark: CardMark) {
        self.nested_marks
            .retain(|kept| !(kept.id == id && kept.plugin == plugin));
        self.nested_marks.push(NestedMark {
            id: id.to_owned(),
            plugin: plugin.to_owned(),
            mark,
        });
    }

    /// The marks on the nested call `id`.
    pub fn marks_of<'a>(
        &'a self,
        id: &'a str,
    ) -> impl Iterator<Item = &'a NestedMark> {
        self.nested_marks.iter().filter(move |mark| mark.id == id)
    }

    /// What came of work the nested call `id` left going: its recorded
    /// end if one arrived, else [`Later::Unseen`] once the parent run
    /// outlived its background work.
    pub fn later_of(&self, id: &str) -> Option<Later> {
        self.nested_later.get(id).cloned().or_else(|| {
            (self.later == Some(Later::Unseen)).then_some(Later::Unseen)
        })
    }

    /// The call ended: its nested calls go, as a stored run never had
    /// them (see [`Self::nested`]).
    pub fn end(&mut self) {
        self.nested = Vec::new();
    }
}

/// `output`'s text blocks joined with nothing between them, cut at
/// [`NESTED_TEXT_CHARS`].
pub fn nested_text(output: &ToolOutput) -> String {
    output
        .content
        .iter()
        .filter_map(|block| match block {
            InputBlock::Text(text) => Some(text.text.as_str()),
            InputBlock::Image(_) => None,
        })
        .flat_map(str::chars)
        .take(NESTED_TEXT_CHARS)
        .collect()
}

/// Whether `id` is a call nested under `call_id`, at any depth: nested
/// ids are `<parent>/<n>`.
pub fn nested_under(id: &str, call_id: &str) -> bool {
    id.strip_prefix(call_id)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// What a tool returned.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct CallResult {
    #[n(0)]
    pub text: String,
    #[cbor(n(1), with = "heiko_ai::cbor_json::option")]
    pub details: Option<Value>,
    #[n(2)]
    pub error: bool,
}

/// What a plugin decided about a tool call, for its card.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum CardMark {
    /// Refused; `reason` went back to the model. `by` names who refused
    /// when that is not the plugin that marks the call: a package a
    /// host plugin runs.
    #[n(0)]
    Blocked {
        #[n(0)]
        reason: String,
        #[n(1)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    /// It ran, and waits for a person to look at it.
    #[n(1)]
    Flagged,
}

/// What a context rewrite left of a tool call in the model's context.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
pub enum Dropped {
    /// The call stays, its result is gone.
    #[n(0)]
    Result,
    /// Neither stays.
    #[n(1)]
    Call,
}

/// A result a plugin cut as it arrived: the lines the model saw of the
/// whole output, and the file holding the whole of it.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct OutputCut {
    #[n(0)]
    pub kept: usize,
    #[n(1)]
    pub lines: usize,
    #[n(2)]
    pub archive: String,
    /// Estimated tokens of the whole output, and of what the model saw.
    #[n(3)]
    pub tokens_before: u64,
    #[n(4)]
    pub tokens_after: u64,
    /// What cutting it cost, in US dollars.
    #[n(5)]
    pub cost: f64,
}

impl OutputCut {
    /// `kept 212 of 4,810 lines · 12k → 900 tokens`.
    pub fn label(&self) -> String {
        use heiko_ui_data::format::{grouped, tokens};
        format!(
            "kept {} of {} lines · {} → {} tokens",
            grouped(self.kept),
            grouped(self.lines),
            tokens(self.tokens_before),
            tokens(self.tokens_after)
        )
    }
}

/// The run a plugin folds a record into.
///
/// Card lookups take any call id the run's events or a plugin's hooks
/// name, nested calls' included (ADR 0018). A nested call has no card:
///
/// - [`Self::attach`] lands on the card of the model's call it came
///   from, so what a plugin draws for it shows there;
/// - [`Self::mark`] keeps the mark on that card's
///   [`CallData::nested_marks`], for the row the card draws for it, and
///   leaves the card's own state alone: a script that catches a blocked
///   call still succeeds;
/// - [`Self::dropped`] and [`Self::cut`] are ignored and answer false: a
///   nested result never reaches the model's context, so no context
///   rewrite drops it and no cut changes what the model saw.
pub trait RunCx {
    /// Places the plugin's anchor `key` at the current point of the
    /// transcript. The plugin draws it at the transcript's point.
    fn transcript(&mut self, key: &str);
    /// [`RunCx::transcript`], for a plugin that draws for others: `by`
    /// names who says what stands there (a Luau package), and the chat
    /// shows that name (ADR 0074).
    fn transcript_by(&mut self, key: &str, by: &str) {
        let _ = by;
        self.transcript(key);
    }
    /// Attaches the plugin's anchor `key` to the card of `call_id`; false
    /// when the run has no such card (yet).
    fn attach(&mut self, call_id: &str, key: &str) -> bool;
    /// Marks what the plugin decided about the call `call_id`; false when
    /// the run has no such card.
    fn mark(&mut self, call_id: &str, mark: CardMark) -> bool;
    /// Marks what the plugin's context rewrite left of the call
    /// `call_id`; false when the run has no such card.
    fn dropped(&mut self, call_id: &str, dropped: Dropped) -> bool;
    /// Says the call `call_id`'s result reached the model cut; false when
    /// the run has no such card.
    fn cut(&mut self, call_id: &str, cut: OutputCut) -> bool;
    /// Names one of the plugin's context rewrites `key`: the rewrite it is
    /// about to make, or, folding a stored rewrite's details
    /// ([`crate::REWRITE`]), the one history placed.
    fn rewrite(&mut self, key: &str);
    /// The run's tool calls so far, in order.
    fn cards(&self) -> Vec<CardInfo>;
    /// The assistant's last text, if any.
    fn last_text(&self) -> Option<String>;
    /// The turn the run is in.
    fn turn(&self) -> u32;
}

/// Picks the argument a person would want to see first: a call's
/// subject (ADR 0060), a path, a pattern, a command. Never JSON.
pub fn summarize_args(args: &Value) -> String {
    let text = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    if let Some(command) =
        ["cmd", "command", "CommandLine"].into_iter().find_map(text)
    {
        return command.to_owned();
    }
    // `write_stdin` reads as the process and what it was typed.
    if let Some(process) = args.get("process_id").and_then(Value::as_i64) {
        return match text("chars") {
            Some(chars) => format!("#{process} ← {}", chars.escape_debug()),
            None => format!("#{process}"),
        };
    }
    if let Some(task_id) = text("TaskId") {
        return match text("Input") {
            Some(input) => format!("{task_id} ← {}", input.escape_debug()),
            None => match text("Action") {
                Some(action) => format!("{action} {task_id}"),
                None => task_id.to_owned(),
            },
        };
    }
    let pattern = ["pattern", "Pattern", "Query"].into_iter().find_map(text);
    let path = [
        "path",
        "Path",
        "file_path",
        "filepath",
        "TargetFile",
        "SearchPath",
        "DirectoryPath",
    ]
    .into_iter()
    .find_map(text);
    // grep and find read best as `"pattern" path`.
    match (pattern, path) {
        (Some(pattern), Some(path)) => format!("\"{pattern}\" {path}"),
        (Some(pattern), None) => format!("\"{pattern}\""),
        (None, Some(path)) => path.to_owned(),
        (None, None) => match (text("id"), text("title")) {
            (Some(id), Some(title)) => format!("{id} · {title}"),
            _ => [
                "url",
                "Url",
                "query",
                "description",
                "task",
                "Role",
                "prompt",
                "Prompt",
                "id",
                "title",
                "tool_name",
            ]
            .into_iter()
            .find_map(text)
            .unwrap_or_default()
            .to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A call's nested events in any order, the call's own end among
    /// them, stragglers after it included: once the call ended, the live
    /// card holds no nested calls, as a stored card never does, and its
    /// result is the call's.
    #[hegel::test(test_cases = 200)]
    fn once_ended_a_live_card_is_the_stored_one(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let steps = tc.draw(
            gs::vecs(hegel::tuples!(
                gs::integers::<u8>().max_value(3),
                gs::sampled_from(vec!["n1", "n2", "n3"]),
            ))
            .max_size(12),
        );
        let end_at = tc.draw(gs::integers::<usize>().max_value(steps.len()));
        let output = |text: &str| ToolOutput::text(text);
        let mut data = CallData::default();
        for (at, (kind, id)) in steps.iter().enumerate() {
            if at == end_at {
                data.result = Some(CallResult {
                    text: "done".into(),
                    details: None,
                    error: false,
                });
                data.end();
            }
            match kind {
                0 => data.nested_start(id, "parent", "bash", &Value::Null),
                1 => data.nested_update(id, &output("going")),
                _ => data.nested_end(id, &output("ok"), false),
            }
        }
        if end_at < steps.len() {
            assert!(data.nested.is_empty(), "{:?}", data.nested);
        }
    }

    /// The case found: a nested call that started after its parent call
    /// ended came back on the finished card.
    #[test]
    fn a_nested_start_after_the_end_is_not_kept() {
        let mut data = CallData::default();
        data.nested_start("n1", "parent", "bash", &Value::Null);
        data.result = Some(CallResult {
            text: "done".into(),
            details: None,
            error: false,
        });
        data.end();
        data.nested_start("n2", "parent", "bash", &Value::Null);
        assert!(data.nested.is_empty());
    }

    /// Pinned (the later-end model found it): a call whose work ended
    /// unseen said so with `null`, which reads back as no end at all, so
    /// a phone's row went on. Each way a call's work stands reads back
    /// as it was.
    #[test]
    fn a_later_end_reads_back_as_it_was() {
        for later in [
            None,
            Some(Later::Unseen),
            Some(Later::Ended(serde_json::json!({"term": {"exitCode": 0}}))),
            Some(Later::Ended(Value::Null)),
        ] {
            let data = CallData {
                later,
                ..CallData::default()
            };
            let json = serde_json::to_string(&data).unwrap();
            assert_eq!(serde_json::from_str::<CallData>(&json).unwrap(), data);
        }
    }
}
