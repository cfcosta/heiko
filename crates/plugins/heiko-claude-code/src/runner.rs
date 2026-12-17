//! Executes a run through the `claude` CLI and streams events into
//! [`ExternalRunSession`].

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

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
    protocol::{ClaudeEvent, parse_line},
};

/// External agent backend invoking the local `claude` CLI.
#[derive(Debug, Clone)]
pub struct ClaudeCodeAgent {
    binary: PathBuf,
}

impl ClaudeCodeAgent {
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

fn saved_session_id(records: &[Value]) -> Option<String> {
    records
        .iter()
        .rev()
        .find_map(|rec| rec.get("session_id").and_then(Value::as_str))
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[async_trait]
impl ExternalAgent for ClaudeCodeAgent {
    async fn run(
        &self,
        mut session: ExternalRunSession,
    ) -> Result<RunResult, StoreError> {
        session.begin().await?;
        let prior_records = session.load_plugin_records(NAME).await?;
        let mut cli_session_id = saved_session_id(&prior_records);
        let mut next_prompt = session.input_text();
        let mut is_first_invocation = true;

        loop {
            if session.is_cancelled() {
                return session.finish(StopReason::Cancelled).await;
            }
            let args = self.build_args(
                &session,
                cli_session_id.as_deref(),
                is_first_invocation && !session.resumed(),
            );
            is_first_invocation = false;

            let outcome = self
                .run_one_invocation(
                    &mut session,
                    &args,
                    &next_prompt,
                    &mut cli_session_id,
                )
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

impl ClaudeCodeAgent {
    fn build_args(
        &self,
        session: &ExternalRunSession,
        cli_session_id: Option<&str>,
        include_system_prompt: bool,
    ) -> Vec<String> {
        let mut args = vec![
            "-p".to_owned(),
            "--output-format".to_owned(),
            "stream-json".to_owned(),
            "--verbose".to_owned(),
            "--include-partial-messages".to_owned(),
            "--dangerously-skip-permissions".to_owned(),
            "--model".to_owned(),
            cli_model_arg(session.model()).to_owned(),
        ];
        if let Some(effort) = session.reasoning().and_then(effort_flag) {
            args.push("--effort".to_owned());
            args.push(effort.to_owned());
        }
        if let Some(sid) = cli_session_id {
            args.push("--resume".to_owned());
            args.push(sid.to_owned());
        } else if include_system_prompt
            && let Some(sys) = session.instructions()
            && !sys.trim().is_empty()
        {
            args.push("--append-system-prompt".to_owned());
            args.push(sys.to_owned());
        }
        args
    }

    async fn run_one_invocation(
        &self,
        session: &mut ExternalRunSession,
        args: &[String],
        prompt: &str,
        cli_session_id: &mut Option<String>,
    ) -> Result<InvocationStop, StoreError> {
        session.start_turn().await;
        let cancel = session.cancel_token().clone();
        let working_dir = session.working_dir().map(PathBuf::from);
        let mut streamed_text_in_msg = false;
        let mut streamed_thinking_in_msg = false;
        let mut seen_tool_ids: HashSet<String> = HashSet::new();
        let mut tool_names: HashMap<String, String> = HashMap::new();
        let mut final_usage = Usage::default();
        let mut final_error: Option<String> = None;
        let mut final_result_text: Option<String> = None;
        let mut new_session_id: Option<String> = None;
        let mut proc = match NdjsonProcess::spawn(
            &self.binary,
            args,
            working_dir.as_deref(),
            Some(prompt),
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
            for event in parse_line(&line) {
                match event {
                    ClaudeEvent::Init { session_id } => {
                        if cli_session_id.as_deref()
                            != Some(session_id.as_str())
                        {
                            *cli_session_id = Some(session_id.clone());
                            new_session_id = Some(session_id);
                        }
                    }
                    ClaudeEvent::TextDelta(delta) => {
                        streamed_text_in_msg = true;
                        session.text_delta(&delta).await;
                    }
                    ClaudeEvent::ThinkingDelta(delta) => {
                        streamed_thinking_in_msg = true;
                        session.thinking_delta(&delta).await;
                    }
                    ClaudeEvent::AssistantText(text) => {
                        if !streamed_text_in_msg {
                            session.text_delta(&text).await;
                        }
                        streamed_text_in_msg = false;
                    }
                    ClaudeEvent::AssistantThinking(thinking) => {
                        if !streamed_thinking_in_msg {
                            session.thinking_delta(&thinking).await;
                        }
                        streamed_thinking_in_msg = false;
                    }
                    ClaudeEvent::ToolUse { id, name, input } => {
                        if seen_tool_ids.insert(id.clone()) {
                            tool_names.insert(id.clone(), name.clone());
                            session.tool_start(&id, &name, input).await;
                        }
                    }
                    ClaudeEvent::ToolResult {
                        tool_use_id,
                        text,
                        details,
                        is_error,
                    } => {
                        let name = tool_names
                            .get(&tool_use_id)
                            .map(String::as_str)
                            .unwrap_or("tool");
                        let mut output = ToolOutput::text(text);
                        output.details = details;
                        session
                            .tool_end(&tool_use_id, name, output, is_error)
                            .await;
                        // Close this turn's assistant+tool_result batch so
                        // the next assistant response starts a fresh turn.
                        session
                            .end_turn(
                                Usage::default(),
                                MessageStop::ToolUse,
                                None,
                            )
                            .await?;
                        streamed_text_in_msg = false;
                        streamed_thinking_in_msg = false;
                    }
                    ClaudeEvent::Result {
                        session_id,
                        text,
                        is_error,
                        usage,
                    } => {
                        if let Some(sid) = session_id
                            && cli_session_id.as_deref() != Some(sid.as_str())
                        {
                            *cli_session_id = Some(sid.clone());
                            new_session_id = Some(sid);
                        }
                        final_usage = usage;
                        if is_error {
                            final_error = Some(if text.is_empty() {
                                "Claude Code returned an error".to_owned()
                            } else {
                                text
                            });
                        } else if !text.is_empty() {
                            final_result_text = Some(text);
                        }
                    }
                }
            }
        }

        let outcome = proc.finish().await;

        if let Some(sid) = new_session_id {
            session
                .save_plugin_record(NAME, &json!({ "session_id": sid }))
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
                format!("claude exited with code {:?}", outcome.exit_code)
            } else {
                format!("claude failed: {detail}")
            };
            session
                .end_turn(final_usage, MessageStop::Error, Some(err.clone()))
                .await?;
            return Ok(InvocationStop::Error(err));
        }

        // If the CLI produced a final result text without streaming any text
        // delta in the last turn, emit it now.
        if !session.has_active_turn()
            && let Some(text) = final_result_text
        {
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
            panic!("ClaudeCodeAgent must not call Llm::open");
        }
    }

    struct OneResolver(Arc<dyn ExternalAgent>);
    impl ExternalResolver for OneResolver {
        fn resolve(&self, _model: &str) -> Option<Arc<dyn ExternalAgent>> {
            Some(self.0.clone())
        }
    }

    #[tokio::test]
    async fn fake_claude_cli_streams_tool_calls_and_resumes_session() {
        let dir = std::env::temp_dir()
            .join(format!("heiko-claude-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let script = dir.join("fake-claude.sh");
        fs::write(
            &script,
            r#"#!/bin/sh
cat >/dev/null
RESUMED=0
for arg in "$@"; do
  if [ "$arg" = "sid-xyz" ]; then RESUMED=1; fi
done
printf '{"type":"system","subtype":"init","session_id":"sid-xyz"}\n'
if [ "$RESUMED" = "1" ]; then
  printf '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Resumed OK"}}}\n'
  printf '{"type":"result","session_id":"sid-xyz","is_error":false,"result":"Resumed OK","total_cost_usd":0.02,"usage":{"input_tokens":5,"output_tokens":3}}\n'
else
  printf '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tu_1","name":"Read","input":{"file_path":"hello.txt"}}]}}\n'
  printf '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tu_1","content":"hello"}]},"tool_use_result":{"file":{"numLines":1}}}\n'
  printf '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Done!"}}}\n'
  printf '{"type":"result","session_id":"sid-xyz","is_error":false,"result":"Done!","total_cost_usd":0.05,"usage":{"input_tokens":12,"output_tokens":4}}\n'
fi
"#,
        )
        .expect("write script");
        let mut perms = fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&script, perms).unwrap();

        let store: Store = Arc::new(SqliteStore::memory().await.unwrap());
        let backend: Arc<dyn ExternalAgent> =
            Arc::new(ClaudeCodeAgent::new(script));
        let agent = Agent::new(UnusedLlm)
            .model("claude-code/sonnet")
            .working_dir(&dir)
            .with_external_resolver(Arc::new(OneResolver(backend)));

        let first = agent
            .start("read hello.txt", &store)
            .outcome()
            .await
            .expect("first run succeeds");
        assert_eq!(first.text, "Done!");
        assert_eq!(first.stop, StopReason::Stop);

        let second = agent
            .resume(&first.run)
            .start("now continue", &store)
            .outcome()
            .await
            .expect("resumed run succeeds");
        assert_eq!(second.text, "Resumed OK");
        assert_eq!(second.stop, StopReason::Stop);

        let _ = fs::remove_dir_all(&dir);
    }
}
