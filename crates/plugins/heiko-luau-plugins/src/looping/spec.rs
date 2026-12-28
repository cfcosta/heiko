//! A test script is a first session and a sequence of explicit operations.
//! Settings and model responses belong to the scenario. Only the turn
//! naming a commit can emit it.

use std::collections::BTreeMap;

use heiko_agent::agent::Run;
use heiko_ai::responses::request::ReasoningEffort;
use heiko_scripted::{ScriptedModel, TurnBuilder};
use serde::Deserialize;
use serde_json::Value;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Script {
    pub prompt: Option<String>,
    pub steer: Steering,
    pub commits: Vec<Commit>,
    pub steps: Vec<Step>,
    model: Vec<Sequence<Part>>,
    pub name: Option<String>,
    pub plugins: Vec<Plugin>,
    pub agent: Option<heiko_ui_plugin::agents::Identity>,
    pub clock: Option<u64>,
    pub retry: Option<Retry>,
    pub reasoning: Option<ReasoningEffort>,
    pub settings: serde_json::Map<String, Value>,
    pub files: Tree,
    pub skills: Option<Tree>,
    pub data: Tree,
    pub checkout: Option<Checkout>,
    pub tools: BTreeMap<String, Sequence<Reply>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Entries<T> {
    Many(Vec<T>),
    One(T),
}

#[derive(Clone, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum Reply {
    Text(String),
    Failure { error: String },
}

#[derive(Clone, Deserialize)]
#[serde(try_from = "Entries<T>", bound(deserialize = "T: Deserialize<'de>"))]
pub(super) struct Sequence<T> {
    pub prefix: Vec<T>,
    pub last: T,
}

impl<T> TryFrom<Entries<T>> for Sequence<T> {
    type Error = &'static str;
    fn try_from(entries: Entries<T>) -> Result<Self, Self::Error> {
        let mut prefix = match entries {
            Entries::Many(items) => items,
            Entries::One(last) => {
                return Ok(Self {
                    prefix: Vec::new(),
                    last,
                });
            }
        };
        let last = prefix.pop().ok_or("expected at least one item")?;
        Ok(Self { prefix, last })
    }
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Part {
    Text {
        text: String,
    },
    Thinking {
        thinking: String,
    },
    Tool {
        tool: String,
        #[serde(default)]
        args: serde_json::Map<String, Value>,
    },
    Usage {
        usage: Usage,
    },
    Cost {
        cost: f64,
    },
    Delay {
        delay: u64,
    },
    Failure {
        failure: Failure,
    },
    Error {
        error: Error,
    },
    Stop {
        stop: heiko_ai::message::StopReason,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Usage {
    input: u64,
    output: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Failure {
    message: String,
    #[serde(with = "Class")]
    class: heiko_ai::retry::Class,
}
#[derive(Deserialize)]
#[serde(remote = "heiko_ai::retry::Class", rename_all = "snake_case")]
enum Class {
    Retryable,
    ContextOverflow,
    Fatal,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Error {
    code: String,
    message: String,
}

impl Part {
    fn apply(turn: TurnBuilder, part: Self) -> TurnBuilder {
        match part {
            Self::Text { text } => turn.text(text),
            Self::Thinking { thinking } => turn.thinking(thinking),
            Self::Tool { tool, args } => {
                turn.tool_call(tool, Value::Object(args))
            }
            Self::Usage { usage } => turn.usage(usage.input, usage.output),
            Self::Cost { cost } => turn.cost(cost),
            Self::Delay { delay } => {
                turn.delay(std::time::Duration::from_millis(delay))
            }
            Self::Failure { failure } => {
                turn.failure(failure.message, failure.class)
            }
            Self::Error { error } => turn.error(error.code, error.message),
            Self::Stop { stop } => turn.stop(stop),
        }
    }
}

impl Script {
    pub fn take_model(&mut self) -> ScriptedModel {
        std::mem::take(&mut self.model).into_iter().fold(
            ScriptedModel::new(),
            |model, turn| {
                model.turn(|builder| {
                    turn.prefix
                        .into_iter()
                        .chain([turn.last])
                        .fold(builder, Part::apply)
                })
            },
        )
    }

    pub fn parse(value: &Value) -> Result<Self, String> {
        let script = Self::deserialize(value)
            .map_err(|error| format!("invalid loop script: {error}"))?;
        if script.checkout.is_none()
            && (!script.commits.is_empty()
                || script.steps.iter().any(|step| match step {
                    Step::Fresh(input) | Step::Resume(input) => {
                        !input.commits.is_empty()
                    }
                    Step::Compact {} => false,
                }))
        {
            return Err("turn commits require a checkout".into());
        }
        Ok(script)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Checkout {
    pub name: heiko_ui_plugin::forge::RepositoryName,
    #[serde(default)]
    pub files: Tree,
}

pub(super) type Tree = BTreeMap<Relative, File>;

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(try_from = "String")]
pub(super) struct Relative(String);

impl TryFrom<String> for Relative {
    type Error = String;
    fn try_from(path: String) -> Result<Self, Self::Error> {
        if path.contains(['\\', '\0'])
            || path.split('/').any(|part| matches!(part, "" | "." | ".."))
            || std::path::Path::new(&path).has_root()
        {
            return Err(format!("expected a relative file name, got {path:?}"));
        }
        Ok(Self(path))
    }
}

impl Relative {
    pub fn name(self) -> String {
        self.0
    }
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum File {
    Text(String),
    Bytes { base64: String },
    Png { png: Size },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Size {
    pub width: std::num::NonZeroU32,
    pub height: std::num::NonZeroU32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plugin {
    pub name: String,
    #[serde(default)]
    pub settings: serde_json::Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Retry {
    pub max_attempts: u32,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Step {
    Fresh(Input),
    Resume(Input),
    Compact {},
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Input {
    pub prompt: String,
    #[serde(default)]
    pub steer: Steering,
    #[serde(default)]
    pub commits: Vec<Commit>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Commit {
    pub turn: std::num::NonZeroU32,
    pub change: String,
    pub paths: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(untagged)]
pub(super) enum Steering {
    #[default]
    None,
    One(String),
    Many(Vec<String>),
}

impl Steering {
    pub fn apply(&self, run: &Run) {
        let texts: &[String] = match self {
            Self::None => &[],
            Self::One(text) => std::slice::from_ref(text),
            Self::Many(texts) => texts,
        };
        for text in texts {
            run.steer(text.as_str());
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reject_impossible_files_and_commits_before_running_a_loop() {
        let commit = json!({"turn":1,"change":"a","paths":["lib.rs"]});
        for spec in [
            json!({"commits":[commit]}),
            json!({"steps":[{"kind":"fresh","prompt":"go","commits":[commit]}]}),
            json!({"checkout":{"name":"../repo"}}),
            json!({"files":["stray"]}),
            json!({"settings":["stray"]}),
            json!({"plugins":[{"name":"other","settings":false}]}),
            json!({"files":{"../escape":"no"}}),
            json!({"files":{"/root":"no"}}),
            json!({"data":{"x":{"base64":"","png":{"width":1,"height":1}}}}),
            json!({"skills":{"x":{"png":{"width":4294967297_u64,"height":1}}}}),
            json!({"files":{"x":{"png":{"width":0,"height":1}}}}),
        ] {
            assert!(Script::parse(&spec).is_err(), "{spec}");
        }
    }

    #[test]
    fn model_parts_have_one_interpretation() {
        for part in [
            json!([]),
            json!({"ignore": "typo"}),
            json!({"tool":"edit","args":["not a table"]}),
            json!({"text":"ok","error":{"code":"oops","message":"bad"}}),
            json!({"failure":{"class":"transient","message":"out"}}),
            json!({"stop":"truncated"}),
            json!({"usage":{"input":"100","output":1}}),
        ] {
            assert!(Script::parse(&json!({"model":[part]})).is_err(), "{part}");
        }
    }

    #[test]
    fn tool_scripts_have_a_final_reply() {
        for replies in [
            json!([]),
            json!([42]),
            json!([{"error":"bad","extra":false}]),
            json!({"error":false}),
        ] {
            assert!(
                Script::parse(&json!({"tools":{"read":replies}})).is_err(),
                "{replies}"
            );
        }
        let script = Script::parse(
            &json!({"tools":{"read":["file",{"error":"missing"}]}}),
        )
        .unwrap();
        let read = &script.tools["read"];
        assert_eq!(read.prefix.len(), 1);
        assert!(
            matches!(&read.last,super::Reply::Failure{error} if error=="missing")
        );
    }

    #[test]
    fn a_step_needs_one_operation_and_its_own_arguments() {
        for step in [
            json!({"prompt":"a"}),
            json!({"kind":"compact","prompt":"a"}),
            json!({"kind":"resume"}),
            json!({"kind":"fresh","prompt":"a","resume":true}),
            json!({"kind":"resume","prompt":"a","steer":[1]}),
        ] {
            assert!(
                serde_json::from_value::<Step>(step.clone()).is_err(),
                "{step}"
            );
        }
    }
}
