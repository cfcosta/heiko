//! Agent transcript wire-validity and fork isolation laws (Law #4):
//!
//! 1. **Wire-validity of every outbound LLM request:** across arbitrary
//!    sequences of multi-turn tool calls (succeeding & failing, 1..=3 calls
//!    per turn), resumes, and forks, every outbound `Request` sent to the
//!    model starts with a `User` message, pairs every `ToolCall` with its
//!    exact `ToolResult` immediately after, and never emits orphaned or
//!    duplicate tool results.
//! 2. **Fork isolation:** forking 1..=3 child runs from a parent checkpoint
//!    and running arbitrary turns, tool calls, and resumes on the forks
//!    never mutates the parent's persisted transcript in SQLite, while each
//!    fork's transcript preserves the exact parent prefix before diverging.

use std::collections::BTreeSet;

use async_trait::async_trait;
use hegel::generators as gs;
use heiko_agent::{
    agent::Agent,
    error::ToolError,
    tool::{AgentTool, ToolCtx, ToolOutput},
};
use heiko_ai::message::{AssistantBlock, Message};
use heiko_testing::{block_on, scripted::ScriptedModel};
use serde_json::{Value, json};

use crate::common::stored;

struct SimpleTool {
    name: &'static str,
    fail: bool,
    schema: Value,
}

impl SimpleTool {
    fn new(name: &'static str, fail: bool) -> Self {
        Self {
            name,
            fail,
            schema: json!({
                "type": "object",
                "properties": { "n": { "type": "integer" } },
                "additionalProperties": true
            }),
        }
    }
}

#[async_trait]
impl AgentTool for SimpleTool {
    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        "test tool"
    }

    fn parameters(&self) -> &Value {
        &self.schema
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        if self.fail {
            Err(ToolError::other("boom"))
        } else {
            Ok(ToolOutput::text(args.to_string()))
        }
    }
}

/// Checks provider wire invariants on an outbound request's transcript.
fn assert_wire_valid(messages: &[Message]) {
    assert!(!messages.is_empty(), "outbound request has empty messages");
    assert!(
        matches!(messages[0], Message::User(_)),
        "transcript must start with a User message, got {:?}",
        messages[0].role()
    );

    let mut i = 0;
    while i < messages.len() {
        match &messages[i] {
            Message::User(_) => {
                i += 1;
            }
            Message::Assistant(assistant) => {
                let expected: BTreeSet<&str> = assistant
                    .content
                    .iter()
                    .filter_map(|block| match block {
                        AssistantBlock::ToolCall(call) => {
                            Some(call.id.as_str())
                        }
                        _ => None,
                    })
                    .collect();
                i += 1;
                if expected.is_empty() {
                    continue;
                }
                let mut seen: BTreeSet<&str> = BTreeSet::new();
                while i < messages.len()
                    && let Message::ToolResult(res) = &messages[i]
                {
                    assert!(
                        expected.contains(res.tool_call_id.as_str()),
                        "orphaned tool result {:?} not in preceding calls {:?}",
                        res.tool_call_id,
                        expected
                    );
                    assert!(
                        seen.insert(res.tool_call_id.as_str()),
                        "duplicate tool result for call {:?}",
                        res.tool_call_id
                    );
                    i += 1;
                }
                assert_eq!(
                    seen, expected,
                    "missing tool results: expected {expected:?}, got {seen:?}"
                );
            }
            Message::ToolResult(res) => {
                panic!(
                    "stray tool result {:?} without preceding assistant tool call",
                    res.tool_call_id
                );
            }
        }
    }
}

#[test]
fn every_outbound_request_has_valid_tool_call_pairing() {
    hegel::hegel(|tc| {
        let mut llm = ScriptedModel::new();

        let phases = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
        for _ in 0..phases {
            let tool_turns =
                tc.draw(gs::integers::<usize>().min_value(0).max_value(2));
            for _ in 0..tool_turns {
                let n_calls =
                    tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
                let mut fails = Vec::with_capacity(n_calls);
                for _ in 0..n_calls {
                    fails.push(tc.draw(gs::booleans()));
                }
                llm = llm.turn(move |mut t| {
                    t = t.text("working");
                    for fail in fails {
                        let tool = if fail { "fail_tool" } else { "ok_tool" };
                        t = t.tool_call(tool, json!({ "n": 1 }));
                    }
                    t
                });
            }
            llm = llm.turn(|t| t.text("done"));
        }

        block_on(async {
            let store = heiko_store_sqlite::memory().await.unwrap();
            let agent = Agent::new(llm.clone())
                .tool(SimpleTool::new("ok_tool", false))
                .tool(SimpleTool::new("fail_tool", true));

            let first = agent.run("start", &store).await.unwrap();
            let mut active = first.run.clone();
            for p in 1..phases {
                let do_fork = tc.draw(gs::booleans());
                if do_fork {
                    let forked = agent
                        .fork(&first.checkpoint())
                        .run(&format!("fork-{p}"), &store)
                        .await
                        .unwrap();
                    active = forked.run;
                } else {
                    agent
                        .resume(&active)
                        .run(&format!("resume-{p}"), &store)
                        .await
                        .unwrap();
                }
            }

            let requests = llm.requests();
            assert!(!requests.is_empty());
            for req in &requests {
                assert_wire_valid(&req.transcript);
            }
        });
    });
}

#[test]
fn fork_and_mutate_never_alters_parent_transcript() {
    hegel::hegel(|tc| {
        let parent_tool_turns =
            tc.draw(gs::integers::<usize>().min_value(0).max_value(2));
        let fork_count =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(3));

        let mut llm = ScriptedModel::new();
        let mut seq: usize = 0;

        // Parent turns.
        for _ in 0..parent_tool_turns {
            seq += 1;
            llm = llm.turn(move |t| {
                t.text("parent step").tool_call("echo", json!({ "n": seq }))
            });
        }
        llm = llm.turn(|t| t.text("parent done"));

        // Fork turns (each fork runs 0..=2 tool turns + final answer + optional resume).
        let mut fork_resumes = Vec::with_capacity(fork_count);
        for f in 0..fork_count {
            let turns =
                tc.draw(gs::integers::<usize>().min_value(0).max_value(2));
            for _ in 0..turns {
                seq += 1;
                llm = llm.turn(move |t| {
                    t.text("fork step").tool_call("echo", json!({ "n": seq }))
                });
            }
            llm = llm.turn(move |t| t.text(format!("fork {f} done")));

            let resume = tc.draw(gs::booleans());
            fork_resumes.push(resume);
            if resume {
                llm = llm.turn(move |t| t.text(format!("fork {f} resumed")));
            }
        }

        block_on(async {
            let store = heiko_store_sqlite::memory().await.unwrap();
            let agent =
                Agent::new(llm.clone()).tool(SimpleTool::new("echo", false));

            let parent = agent.run("parent prompt", &store).await.unwrap();
            let parent_entries_before =
                store.transcript(&parent.run.0).await.unwrap();
            let parent_msgs_before = stored(&store, &parent.run.0).await;
            assert!(!parent_msgs_before.is_empty());

            let mut fork_runs = Vec::with_capacity(fork_count);
            for (f, resume) in fork_resumes.into_iter().enumerate() {
                let forked = agent
                    .fork(&parent.checkpoint())
                    .run(&format!("fork prompt {f}"), &store)
                    .await
                    .unwrap();
                if resume {
                    agent
                        .resume(&forked.run)
                        .run(&format!("resume fork {f}"), &store)
                        .await
                        .unwrap();
                }
                fork_runs.push(forked.run);
            }

            // Parent transcript must be completely unchanged.
            let parent_entries_after =
                store.transcript(&parent.run.0).await.unwrap();
            assert_eq!(parent_entries_before, parent_entries_after);

            // Every fork must start with the parent's persisted message prefix.
            for fork_run in fork_runs {
                let fork_msgs = stored(&store, &fork_run.0).await;
                assert!(
                    fork_msgs.len() > parent_msgs_before.len(),
                    "fork should extend parent transcript"
                );
                assert_eq!(
                    &fork_msgs[..parent_msgs_before.len()],
                    &parent_msgs_before[..]
                );
            }
        });
    });
}
