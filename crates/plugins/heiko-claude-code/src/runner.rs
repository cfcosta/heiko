//! What the `claude` CLI is started with and what its lines mean:
//! [`ClaudeCode`] as the [`CliBackend`] the shared runner drives.

use heiko_agent::{external::ExternalRunSession, tool::ToolOutput};
use heiko_cli_agent::{
    config::effort_flag,
    runner::{CliBackend, Invocation, Reported},
};
use heiko_store::StoreError;
use heiko_ui_plugin::provider::ModelOption;

use crate::{
    ClaudeCode,
    MODEL_PREFIX,
    cli_model_arg,
    plan_models,
    protocol::{ClaudeEvent, parse_line},
};

/// What reading one `claude` invocation remembers.
#[derive(Default)]
pub struct Turn {
    streamed_text_in_msg: bool,
    streamed_thinking_in_msg: bool,
    final_result_text: Option<String>,
}

impl CliBackend for ClaudeCode {
    const MODEL_PREFIX: &'static str = MODEL_PREFIX;
    const CATALOG: &'static str =
        "Runs agents through the Claude Code CLI and its native tools";
    const SESSION_KEY: &'static str = "session_id";

    type Turn = Turn;

    fn plan_models() -> Vec<ModelOption> {
        plan_models()
    }

    /// `claude` reads the prompt from stdin, and a new session takes the
    /// system prompt as a flag.
    fn invocation(
        session: &ExternalRunSession<'_>,
        cli_session_id: Option<&str>,
        prompt: &str,
        first: bool,
    ) -> Invocation {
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
        } else if first
            && let Some(sys) = session.instructions()
            && !sys.trim().is_empty()
        {
            args.push("--append-system-prompt".to_owned());
            args.push(sys.to_owned());
        }
        Invocation {
            args,
            stdin: Some(prompt.to_owned()),
        }
    }

    async fn on_line(
        turn: &mut Turn,
        line: &str,
        session: &mut ExternalRunSession<'_>,
        reported: &mut Reported,
    ) -> Result<(), StoreError> {
        for event in parse_line(line) {
            match event {
                ClaudeEvent::Init { session_id } => {
                    reported.session_id = Some(session_id);
                }
                ClaudeEvent::TextDelta(delta) => {
                    turn.streamed_text_in_msg = true;
                    session.text_delta(&delta).await;
                }
                ClaudeEvent::ThinkingDelta(delta) => {
                    turn.streamed_thinking_in_msg = true;
                    session.thinking_delta(&delta).await;
                }
                ClaudeEvent::AssistantText(text) => {
                    if !turn.streamed_text_in_msg {
                        session.text_delta(&text).await;
                    }
                    turn.streamed_text_in_msg = false;
                }
                ClaudeEvent::AssistantThinking(thinking) => {
                    if !turn.streamed_thinking_in_msg {
                        session.thinking_delta(&thinking).await;
                    }
                    turn.streamed_thinking_in_msg = false;
                }
                ClaudeEvent::ToolUse { id, name, input } => {
                    session.tool_start(&id, &name, input).await;
                }
                ClaudeEvent::ToolResult {
                    tool_use_id,
                    text,
                    details,
                    is_error,
                } => {
                    let mut output = ToolOutput::text(text);
                    output.details = details;
                    session.tool_result(&tool_use_id, output, is_error).await?;
                    turn.streamed_text_in_msg = false;
                    turn.streamed_thinking_in_msg = false;
                }
                ClaudeEvent::Result {
                    session_id,
                    text,
                    is_error,
                    usage,
                } => {
                    if session_id.is_some() {
                        reported.session_id = session_id;
                    }
                    reported.usage = usage;
                    if is_error {
                        reported.error = Some(if text.is_empty() {
                            "Claude Code returned an error".to_owned()
                        } else {
                            text
                        });
                    } else if !text.is_empty() {
                        turn.final_result_text = Some(text);
                    }
                }
            }
        }
        Ok(())
    }

    /// The final result text, when the last turn streamed no text delta.
    fn unstreamed_text(
        turn: Turn,
        session: &ExternalRunSession<'_>,
    ) -> Option<String> {
        turn.final_result_text
            .filter(|_| !session.has_active_turn())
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
        event::{LimitKind, StopReason},
        external::{ExternalAgent, ExternalResolver},
        limits::Limits,
    };
    use heiko_ai::{
        llm::{Llm, LlmError, LlmSession},
        responses::request::Settings,
    };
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
            panic!("the claude runner must not call Llm::open");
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
  printf '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tu_1","name":"Read","input":{"file_path":"hello.txt"}}]}}\n'
  printf '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tu_1","content":"hello"}]},"tool_use_result":{"file":{"numLines":1}}}\n'
  printf '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tu_1","name":"Read","input":{"file_path":"later.txt"}}]}}\n'
  printf '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tu_1","content":"later"}]},"tool_use_result":{"file":{"numLines":1}}}\n'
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
            Arc::new(CliAgent::<ClaudeCode>::new(script));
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
        // One repeated notification within the first batch, then a new
        // call with the same provider ID after that batch closed.
        let history = store.transcript(&first.run.0).await.unwrap();
        let pairs = history
            .exchanges()
            .flat_map(|e| e.calls())
            .map(|pair| {
                (
                    pair.call().arguments["file_path"].as_str().unwrap(),
                    heiko_ai_types::message::text_of(&pair.result().content),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            pairs,
            [
                ("hello.txt", "hello".to_string()),
                ("later.txt", "later".to_string())
            ]
        );

        let second = agent
            .resume(&first.run)
            .start("now continue", &store)
            .outcome()
            .await
            .expect("resumed run succeeds");
        assert_eq!(second.text, "Resumed OK");
        assert_eq!(second.stop, StopReason::Stop);

        // Stop at the first completed batch even if another assistant
        // line is already buffered. Resuming gets a fresh turn budget.
        let limited = agent.limits(Limits::default().max_turns(1));
        let first = limited.run("read", &store).await.unwrap();
        let id = &first.run;
        assert_eq!(first.stop, StopReason::Limit(LimitKind::Turns));
        let history = store.transcript(&id.0).await.unwrap();
        assert_eq!(history.exchanges().flat_map(|e| e.calls()).count(), 1);
        assert_eq!(store.run(&id.0).await.unwrap().unwrap().turns, 1);
        let next = limited.resume(id).run("continue", &store).await.unwrap();
        assert_eq!(next.text, "Resumed OK");
        assert_eq!(next.stop, StopReason::Limit(LimitKind::Turns));
        assert_eq!(store.run(&id.0).await.unwrap().unwrap().turns, 2);

        let _ = fs::remove_dir_all(&dir);
    }
}
