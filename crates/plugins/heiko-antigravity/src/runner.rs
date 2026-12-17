//! Executes a run through the `agy` CLI and streams events into
//! [`ExternalRunSession`].

use std::{collections::HashSet, path::PathBuf};

use async_trait::async_trait;
use heiko_agent::{
    event::StopReason,
    external::{ExternalAgent, ExternalRunSession},
    runner::RunResult,
    tool::ToolOutput,
};
use heiko_ai::{
    message::{StopReason as MessageStop, Usage},
    responses::request::ReasoningEffort,
};
use heiko_cli_agent::process::NdjsonProcess;
use heiko_store::StoreError;
use serde_json::{Value, json};

use crate::{
    NAME,
    cli_model_arg,
    protocol::{AgyEvent, parse_line},
};

/// External agent backend invoking the local `agy` CLI.
#[derive(Debug, Clone)]
pub struct AntigravityAgent {
    binary: PathBuf,
}

impl AntigravityAgent {
    pub fn new(binary: PathBuf) -> Self {
        Self { binary }
    }
}

fn effort_flag(effort: ReasoningEffort) -> Option<&'static str> {
    match effort {
        ReasoningEffort::None | ReasoningEffort::Minimal => None,
        ReasoningEffort::Low => Some("low"),
        ReasoningEffort::Medium => Some("medium"),
        ReasoningEffort::High => Some("high"),
        ReasoningEffort::Xhigh => Some("xhigh"),
        ReasoningEffort::Max => Some("max"),
    }
}

fn saved_conversation_id(records: &[Value]) -> Option<String> {
    records
        .iter()
        .rev()
        .find_map(|rec| rec.get("conversation_id").and_then(Value::as_str))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[async_trait]
impl ExternalAgent for AntigravityAgent {
    async fn run(
        &self,
        mut session: ExternalRunSession,
    ) -> Result<RunResult, StoreError> {
        session.begin().await?;
        let prior_records = session.load_plugin_records(NAME).await?;
        let mut conversation_id = saved_conversation_id(&prior_records);
        let mut next_prompt = session.input_text();
        let mut is_first_invocation = true;

        loop {
            if session.is_cancelled() {
                return session.finish(StopReason::Cancelled).await;
            }
            let prompt_for_cli = if is_first_invocation
                && conversation_id.is_none()
                && !session.resumed()
                && let Some(sys) = session.instructions()
                && !sys.trim().is_empty()
            {
                format!("{sys}\n\n{next_prompt}")
            } else {
                next_prompt.clone()
            };
            is_first_invocation = false;

            let args = self.build_args(
                &session,
                conversation_id.as_deref(),
                &prompt_for_cli,
            );

            let outcome = self
                .run_one_invocation(&mut session, &args, &mut conversation_id)
                .await?;

            match outcome {
                InvocationStop::Done => {}
                InvocationStop::Cancelled => {
                    return session.finish(StopReason::Cancelled).await;
                }
                InvocationStop::Error(err) => {
                    return session.finish(StopReason::Error(err)).await;
                }
            }

            if let Some(steered) = session.next_steer().await? {
                next_prompt = steered.text;
                continue;
            }
            if let Some(continued) = session.check_before_stop().await? {
                next_prompt = continued;
                continue;
            }
            return session.finish(StopReason::Stop).await;
        }
    }
}

enum InvocationStop {
    Done,
    Cancelled,
    Error(String),
}

impl AntigravityAgent {
    fn build_args(
        &self,
        session: &ExternalRunSession,
        conversation_id: Option<&str>,
        prompt: &str,
    ) -> Vec<String> {
        let mut args = vec![
            "--output-format".to_owned(),
            "stream-json".to_owned(),
            "--dangerously-skip-permissions".to_owned(),
            "--model".to_owned(),
            cli_model_arg(session.model()).to_owned(),
        ];
        if let Some(effort) = session.reasoning().and_then(effort_flag) {
            args.push("--effort".to_owned());
            args.push(effort.to_owned());
        }
        if let Some(cid) = conversation_id {
            args.push("--conversation".to_owned());
            args.push(cid.to_owned());
        }
        args.push(format!("-p={prompt}"));
        args
    }

    async fn run_one_invocation(
        &self,
        session: &mut ExternalRunSession,
        args: &[String],
        conversation_id: &mut Option<String>,
    ) -> Result<InvocationStop, StoreError> {
        session.start_turn().await;
        let cancel = session.cancel_token().clone();
        let working_dir = session.working_dir().map(PathBuf::from);
        let mut started_tools: HashSet<u64> = HashSet::new();
        let mut finished_tools: HashSet<u64> = HashSet::new();
        let mut streamed_any_text = false;
        let mut final_usage = Usage::default();
        let mut final_error: Option<String> = None;
        let mut final_response: Option<String> = None;
        let mut new_conversation_id: Option<String> = None;

        let mut proc = match NdjsonProcess::spawn(
            &self.binary,
            args,
            working_dir.as_deref(),
            None,
            cancel,
        ) {
            Ok(proc) => proc,
            Err(err) => {
                session
                    .end_turn(
                        final_usage,
                        MessageStop::Error,
                        Some(err.clone()),
                    )
                    .await?;
                return Ok(InvocationStop::Error(err));
            }
        };

        while let Some(line) = proc.next_line().await {
            let Some(event) = parse_line(&line) else {
                continue;
            };
            match event {
                AgyEvent::Init {
                    conversation_id: cid,
                } => {
                    if conversation_id.as_deref() != Some(cid.as_str()) {
                        *conversation_id = Some(cid.clone());
                        new_conversation_id = Some(cid);
                    }
                }
                AgyEvent::AgentResponse {
                    text_delta,
                    thinking_delta,
                    ..
                } => {
                    if let Some(thinking) = thinking_delta {
                        session.thinking_delta(&thinking).await;
                    }
                    if let Some(delta) = text_delta {
                        streamed_any_text = true;
                        session.text_delta(&delta).await;
                    }
                }
                AgyEvent::Tool {
                    step_index,
                    state,
                    tool_name,
                    parameters,
                    output,
                    error,
                } => {
                    let call_id = format!("agy-step-{step_index}");
                    if started_tools.insert(step_index) {
                        session
                            .tool_start(&call_id, &tool_name, parameters)
                            .await;
                    }
                    let is_terminal = matches!(
                        state.as_str(),
                        "DONE" | "ERROR" | "CANCELLED" | "FAILED"
                    );
                    if is_terminal && finished_tools.insert(step_index) {
                        let is_error = state != "DONE" || error.is_some();
                        let text = error.or(output).unwrap_or_default();
                        session
                            .tool_end(
                                &call_id,
                                &tool_name,
                                ToolOutput::text(text),
                                is_error,
                            )
                            .await;
                        session
                            .end_turn(
                                Usage::default(),
                                MessageStop::ToolUse,
                                None,
                            )
                            .await?;
                        streamed_any_text = false;
                    } else if let Some(partial) = output
                        && !partial.is_empty()
                    {
                        session
                            .tool_update(&call_id, ToolOutput::text(partial))
                            .await;
                    }
                }
                AgyEvent::Result {
                    conversation_id: cid,
                    status,
                    response,
                    error,
                    usage,
                } => {
                    if let Some(cid) = cid
                        && conversation_id.as_deref() != Some(cid.as_str())
                    {
                        *conversation_id = Some(cid.clone());
                        new_conversation_id = Some(cid);
                    }
                    final_usage = usage;
                    if status != "SUCCESS" || error.is_some() {
                        final_error = Some(error.unwrap_or_else(|| {
                            format!("Antigravity CLI ended with {status}")
                        }));
                    } else if !response.is_empty() {
                        final_response = Some(response);
                    }
                }
            }
        }

        let outcome = proc.finish().await;

        if let Some(cid) = new_conversation_id {
            session
                .save_plugin_record(NAME, &json!({ "conversation_id": cid }))
                .await?;
        }

        if outcome.cancelled || session.is_cancelled() {
            session
                .end_turn(final_usage, MessageStop::Aborted, None)
                .await?;
            return Ok(InvocationStop::Cancelled);
        }

        if let Some(err) = final_error {
            session
                .end_turn(final_usage, MessageStop::Error, Some(err.clone()))
                .await?;
            return Ok(InvocationStop::Error(err));
        }

        if outcome.exit_code != Some(0) {
            let detail = outcome.stderr.trim();
            let err = if detail.is_empty() {
                format!("agy exited with code {:?}", outcome.exit_code)
            } else {
                format!("agy failed: {detail}")
            };
            session
                .end_turn(final_usage, MessageStop::Error, Some(err.clone()))
                .await?;
            return Ok(InvocationStop::Error(err));
        }

        if !streamed_any_text && let Some(text) = final_response {
            session.text_delta(&text).await;
        }
        session
            .end_turn(final_usage, MessageStop::Stop, None)
            .await?;
        Ok(InvocationStop::Done)
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "#[tokio::test] expands to Runtime::block_on"
)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt, sync::Arc};

    use heiko_agent::{
        agent::Agent,
        external::{ExternalAgent, ExternalResolver},
    };
    use heiko_ai::{
        llm::{Llm, LlmError, LlmSession},
        responses::request::Settings,
    };
    use heiko_store::Store;
    use heiko_store_sqlite::SqliteStore;

    use super::*;

    struct UnusedLlm;
    impl Llm for UnusedLlm {
        fn open(
            &self,
            _settings: Settings,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<
                        Output = Result<Box<dyn LlmSession>, LlmError>,
                    > + Send,
            >,
        > {
            panic!("AntigravityAgent must not call Llm::open");
        }
    }

    struct OneResolver(Arc<dyn ExternalAgent>);
    impl ExternalResolver for OneResolver {
        fn resolve(&self, _model: &str) -> Option<Arc<dyn ExternalAgent>> {
            Some(self.0.clone())
        }
    }

    #[tokio::test]
    async fn fake_agy_cli_streams_tool_steps_and_resumes_conversation() {
        let dir = std::env::temp_dir()
            .join(format!("heiko-agy-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let script = dir.join("fake-agy.sh");
        fs::write(
            &script,
            r#"#!/bin/sh
RESUMED=0
for arg in "$@"; do
  if [ "$arg" = "conv-abc" ]; then RESUMED=1; fi
done
printf '{"event":"init","conversation_id":"conv-abc","init":{"cwd":"/tmp","tools":["read_file"]}}\n'
if [ "$RESUMED" = "1" ]; then
  printf '{"event":"step_update","step_update":{"conversation_id":"conv-abc","step_index":1,"state":"DONE","step_type":"agent_response","text_delta":"Resumed AGY"}}\n'
  printf '{"event":"result","result":{"conversation_id":"conv-abc","status":"SUCCESS","response":"Resumed AGY","usage":{"input_tokens":8,"output_tokens":3,"total_tokens":11}}}\n'
else
  printf '{"event":"step_update","step_update":{"conversation_id":"conv-abc","step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"read_file","tool_info":{"name":"read_file","parameters":{"Path":"sample.txt"}}}}\n'
  printf '{"event":"step_update","step_update":{"conversation_id":"conv-abc","step_index":2,"state":"DONE","step_type":"tool","tool_name":"read_file","tool_info":{"name":"read_file","parameters":{"Path":"sample.txt"},"output":"hello world"}}}\n'
  printf '{"event":"step_update","step_update":{"conversation_id":"conv-abc","step_index":3,"state":"ACTIVE","step_type":"agent_response","text_delta":"Found: "}}\n'
  printf '{"event":"step_update","step_update":{"conversation_id":"conv-abc","step_index":3,"state":"DONE","step_type":"agent_response","text_delta":"hello world"}}\n'
  printf '{"event":"result","result":{"conversation_id":"conv-abc","status":"SUCCESS","response":"Found: hello world","usage":{"input_tokens":20,"output_tokens":5,"total_tokens":25}}}\n'
fi
"#,
        )
        .expect("write script");
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        let store: Store = Arc::new(SqliteStore::memory().await.unwrap());
        let backend: Arc<dyn ExternalAgent> =
            Arc::new(AntigravityAgent::new(script));
        let agent = Agent::new(UnusedLlm)
            .model("agy/gemini-4-neon-medium")
            .working_dir(&dir)
            .with_external_resolver(Arc::new(OneResolver(backend)));

        let first = agent
            .start("read sample.txt", &store)
            .outcome()
            .await
            .expect("first run succeeds");
        assert_eq!(first.text, "Found: hello world");
        assert_eq!(first.stop, StopReason::Stop);

        let second = agent
            .resume(&first.run)
            .start("follow up", &store)
            .outcome()
            .await
            .expect("resumed run succeeds");
        assert_eq!(second.text, "Resumed AGY");
        assert_eq!(second.stop, StopReason::Stop);

        let _ = fs::remove_dir_all(&dir);
    }
}
