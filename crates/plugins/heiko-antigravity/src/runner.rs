//! What the `agy` CLI is started with and what its lines mean:
//! [`Antigravity`] as the [`CliBackend`] the shared runner drives.

use std::{collections::HashSet, path::Path, time::Duration};

use heiko_agent::{external::ExternalRunSession, tool::ToolOutput};
use heiko_ai::message::{StopReason as MessageStop, Usage};
use heiko_cli_agent::{
    config::effort_flag,
    process::read_stdout,
    runner::{CliBackend, Invocation, Reported},
};
use heiko_store::StoreError;
use heiko_ui_plugin::provider::ModelOption;

use crate::{
    Antigravity,
    MODEL_PREFIX,
    cli_model_arg,
    parse_models_output,
    plan_models,
    protocol::{AgyEvent, parse_line},
};

/// What reading one `agy` invocation remembers.
#[derive(Default)]
pub struct Turn {
    started_tools: HashSet<u64>,
    finished_tools: HashSet<u64>,
    streamed_any_text: bool,
    final_response: Option<String>,
}

impl CliBackend for Antigravity {
    const MODEL_PREFIX: &'static str = MODEL_PREFIX;
    const CATALOG: &'static str =
        "Runs agents through the Antigravity CLI and its native tools";
    const SESSION_KEY: &'static str = "conversation_id";

    type Turn = Turn;

    fn plan_models() -> Vec<ModelOption> {
        plan_models()
    }

    async fn discover_models(
        binary: &Path,
    ) -> Result<Vec<ModelOption>, String> {
        let out =
            read_stdout(binary, &["models"], Duration::from_secs(15)).await?;
        Ok(parse_models_output(&out))
    }

    /// `agy` takes the prompt as an argument and has no flag for a system
    /// prompt: a new conversation's first prompt carries it.
    fn invocation(
        session: &ExternalRunSession,
        conversation_id: Option<&str>,
        prompt: &str,
        first: bool,
    ) -> Invocation {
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
        if first
            && conversation_id.is_none()
            && let Some(sys) = session.instructions()
            && !sys.trim().is_empty()
        {
            args.push(format!("-p={sys}\n\n{prompt}"));
        } else {
            args.push(format!("-p={prompt}"));
        }
        Invocation { args, stdin: None }
    }

    async fn on_line(
        turn: &mut Turn,
        line: &str,
        session: &mut ExternalRunSession,
        reported: &mut Reported,
    ) -> Result<(), StoreError> {
        let Some(event) = parse_line(line) else {
            return Ok(());
        };
        match event {
            AgyEvent::Init { conversation_id } => {
                reported.session_id = Some(conversation_id);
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
                    turn.streamed_any_text = true;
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
                if turn.started_tools.insert(step_index) {
                    session.tool_start(&call_id, &tool_name, parameters).await;
                }
                let is_terminal = matches!(
                    state.as_str(),
                    "DONE" | "ERROR" | "CANCELLED" | "FAILED"
                );
                if is_terminal && turn.finished_tools.insert(step_index) {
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
                        .end_turn(Usage::default(), MessageStop::ToolUse, None)
                        .await?;
                    turn.streamed_any_text = false;
                } else if let Some(partial) = output
                    && !partial.is_empty()
                {
                    session
                        .tool_update(&call_id, ToolOutput::text(partial))
                        .await;
                }
            }
            AgyEvent::Result {
                conversation_id,
                status,
                response,
                error,
                usage,
            } => {
                if conversation_id.is_some() {
                    reported.session_id = conversation_id;
                }
                reported.usage = usage;
                if status != "SUCCESS" || error.is_some() {
                    reported.error = Some(error.unwrap_or_else(|| {
                        format!("Antigravity CLI ended with {status}")
                    }));
                } else if !response.is_empty() {
                    turn.final_response = Some(response);
                }
            }
        }
        Ok(())
    }

    fn unstreamed_text(
        turn: Turn,
        _session: &ExternalRunSession,
    ) -> Option<String> {
        turn.final_response.filter(|_| !turn.streamed_any_text)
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
    use heiko_agent::event::StopReason;
    use heiko_cli_agent::runner::CliAgent;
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
            panic!("the agy runner must not call Llm::open");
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
            Arc::new(CliAgent::<Antigravity>::new(script));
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
