#[cfg(test)]
mod cases {
    use std::sync::Arc;

    use heiko_agent::{
        event::{RunEvent, StopReason},
        plugin::Trigger,
        tool::{RunId, ToolOutput},
    };
    use heiko_ai::message::{Message, Usage, UsageCost};
    use serde_json::json;

    use super::super::*;
    use crate::plugins::test_fixtures::{
        self,
        FAKE_STORE,
        FAKE_VIEW,
        FakeStoreState,
        FakeViewRecord,
    };

    fn run() -> RunId {
        RunId(Arc::from("r1"))
    }

    fn view() -> RunView {
        RunView::new(run(), "retry-after", "coder", "gpt-5.5")
    }

    /// What plugins cost a run is what they charged, whatever they
    /// report: a check's own `cost` in a report is the plugin's figure,
    /// not a second charge.
    #[hegel::test(test_cases = 200)]
    fn plugin_cost_is_what_plugins_charged(tc: hegel::TestCase) {
        use hegel::generators::{self as gs, Generator as _};
        let mut view = view();
        let mut charged = 0.0;
        let steps = tc.draw(gs::vecs(hegel::tuples!(
            gs::booleans(),
            gs::sampled_from(vec![
                "fake-goal",
                "fake-constitution",
                "fake-reasoning",
            ]),
            // Multiples of 1/1024, so sums are exact.
            gs::integers::<u32>()
                .max_value(1024)
                .map(|n| f64::from(n) / 1024.0),
        )));
        for (charge, plugin, cost) in steps {
            if charge {
                let mut usage = Usage::default();
                usage.cost.total = cost;
                charged += cost;
                view.apply(&RunEvent::PluginCharged {
                    run: run(),
                    plugin: plugin.into(),
                    usage,
                });
            } else {
                // A report that carries a cost of its own.
                view.apply(&RunEvent::PluginReport {
                    run: run(),
                    plugin: plugin.into(),
                    body: serde_json::json!({
                        "kind": "checked", "scores": [], "cost": cost,
                    }),
                });
            }
        }
        assert_eq!(view.usage.plugin_cost, charged);
    }

    fn sample_cut() -> OutputCut {
        OutputCut {
            kept: 212,
            lines: 4810,
            archive: "/data/heiko/repos/app/archive/heiko-output-1.txt".into(),
            tokens_before: 12_000,
            tokens_after: 900,
            cost: 0.0,
        }
    }

    fn fake_view_report(record: FakeViewRecord) -> RunEvent {
        RunEvent::PluginReport {
            run: run(),
            plugin: FAKE_VIEW.into(),
            body: serde_json::to_value(record).unwrap(),
        }
    }

    /// An output a plugin's fold says it cut shows so on its card; one
    /// it does not name stays as it was.
    #[test]
    fn a_pruned_output_shows_on_its_card() {
        test_fixtures::install();
        let mut view = view();
        view.apply(&RunEvent::ToolStart {
            run: run(),
            call_id: "c1".into(),
            tool: "exec_command".into(),
            args: json!({"cmd": "cargo build"}),
            parent: None,
        });
        view.apply(&fake_view_report(FakeViewRecord::Cut {
            call: "c1".into(),
            cut: sample_cut(),
        }));
        view.apply(&RunEvent::ToolEnd {
            run: run(),
            call_id: "c1".into(),
            output: Arc::new(ToolOutput::text("pruned")),
            is_error: false,
            parent: None,
        });
        let Some(Item::Tool(card)) = view.items.last() else {
            panic!("a card")
        };
        let cut = card.cut.clone().unwrap();
        assert_eq!(cut.label(), "kept 212 of 4,810 lines · 12k → 900 tokens");
        assert_eq!(
            cut.archive,
            "/data/heiko/repos/app/archive/heiko-output-1.txt"
        );
        assert_eq!(card.dropped, None);

        // The decider looked, but the result stayed: nothing to say on the card.
        let mut view = self::view();
        view.apply(&RunEvent::ToolStart {
            run: run(),
            call_id: "c1".into(),
            tool: "exec_command".into(),
            args: json!({"cmd": "cargo build"}),
            parent: None,
        });
        view.apply(&fake_view_report(FakeViewRecord::Noop));
        let Some(Item::Tool(card)) = view.items.last() else {
            panic!("a card")
        };
        assert_eq!(card.cut, None);
    }

    #[test]
    fn a_pruned_output_shows_on_its_card_from_history() {
        test_fixtures::install();
        let message = |value: Value| -> Message {
            serde_json::from_value(value).unwrap()
        };
        let usage = json!({"input": 0, "output": 0, "cacheRead": 0,
            "cacheWrite": 0, "totalTokens": 0,
            "cost": {"input": 0, "output": 0, "cacheRead": 0,
                     "cacheWrite": 0, "total": 0}});
        let assistant = |content: Value, stop: &str| {
            message(json!({
                "role": "assistant", "content": content, "api": "responses",
                "provider": "openai", "model": "m", "usage": usage,
                "stopReason": stop, "timestamp": 0
            }))
        };
        // The record is written as the tool runs, before the turn's
        // messages.
        let view = RunView::from_timeline(
            run(),
            "t",
            "a",
            "gpt-6-sol",
            &[
                Stored::Message(message(json!({
                    "role": "user", "content": "fix the build", "timestamp": 0
                }))),
                Stored::Record {
                    plugin: FAKE_VIEW.into(),
                    body: serde_json::to_value(FakeViewRecord::Cut {
                        call: "c1".into(),
                        cut: sample_cut(),
                    })
                    .unwrap(),
                },
                Stored::Message(assistant(
                    json!([{"type": "toolCall", "id": "c1", "name": "exec_command",
                            "arguments": {"cmd": "cargo build"}}]),
                    "toolUse",
                )),
                Stored::Message(message(json!({
                    "role": "toolResult", "toolCallId": "c1",
                    "toolName": "exec_command",
                    "content": [{"type": "text", "text": "pruned"}],
                    "isError": false, "timestamp": 0
                }))),
                Stored::Message(assistant(
                    json!([{"type": "text", "text": "done"}]),
                    "stop",
                )),
            ],
        );
        let cut = view
            .items
            .iter()
            .find_map(|item| match item {
                Item::Tool(card) => card.cut.clone(),
                _ => None,
            })
            .expect("the card says what was cut");
        assert_eq!(cut.label(), "kept 212 of 4,810 lines · 12k → 900 tokens");
    }

    /// What a pass left of each call marks its card: a dropped result
    /// is out of the context, a kept call is not.
    #[test]
    fn a_pruning_pass_marks_its_calls() {
        test_fixtures::install();
        let mut view = view();
        for (call, turn) in [("c1", 1), ("c2", 2)] {
            view.apply(&RunEvent::ToolStart {
                run: run(),
                call_id: call.into(),
                tool: "read".into(),
                args: json!({"path": format!("{call}.rs")}),
                parent: None,
            });
            view.apply(&RunEvent::ToolEnd {
                run: run(),
                call_id: call.into(),
                output: Arc::new(ToolOutput::text("x".repeat(4000))),
                is_error: false,
                parent: None,
            });
            view.apply(&RunEvent::TurnEnd {
                run: run(),
                turn,
                usage: Usage::default(),
            });
        }
        view.apply(&fake_view_report(FakeViewRecord::Dropped {
            call: "c1".into(),
            dropped: Dropped::Result,
        }));
        view.apply(&RunEvent::ContextRewritten {
            run: run(),
            plugin: FAKE_VIEW.into(),
            tokens_before: 2000,
            tokens_after: 1100,
            trigger: Trigger::TurnEnd,
        });
        let cards: Vec<Option<Dropped>> = view
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Tool(card) => Some(card.dropped),
                _ => None,
            })
            .collect();
        assert_eq!(cards, [Some(Dropped::Result), None]);
        let Some(Item::Rewrite { tokens, .. }) = view.items.last() else {
            panic!("a rewrite")
        };
        assert_eq!(*tokens, Some((2000, 1100)));
    }

    /// A plugin's fold marks the calls it decided on, and the mark
    /// outlasts the call's end; a stop it held is its one note, not two.
    #[test]
    fn a_luau_plugins_verdicts_mark_their_calls_and_answers() {
        test_fixtures::install();
        let mut view = view();
        view.apply(&RunEvent::ToolStart {
            run: run(),
            call_id: "c1".into(),
            tool: "write".into(),
            args: serde_json::json!({"path": "a", "content": "maybe"}),
            parent: None,
        });
        view.apply(&fake_view_report(FakeViewRecord::Mark {
            call: "c1".into(),
            mark: CardMark::Flagged,
        }));
        view.apply(&RunEvent::ToolEnd {
            run: run(),
            call_id: "c1".into(),
            output: Arc::new(ToolOutput::text("written")),
            is_error: false,
            parent: None,
        });
        let Some(Item::Tool(card)) = view.items.last() else {
            panic!("a card")
        };
        // Running to its end does not clear the flag.
        assert_eq!(
            card.state,
            ToolState::Flagged {
                plugin: FAKE_VIEW.into(),
            }
        );
        // A held answer is one note, not two.
        view.apply(&fake_view_report(FakeViewRecord::Note {
            key: "c0".into(),
        }));
        view.apply(&RunEvent::Continued {
            run: run(),
            plugin: FAKE_VIEW.into(),
            message: "Your answer breaks rule R6".into(),
        });
        let notes = view
            .items
            .iter()
            .filter(|item| {
                matches!(item, Item::Plugin(_) | Item::Anchor { .. })
            })
            .count();
        assert_eq!(notes, 1);
        // Other plugins' reports only reach the log.
        let before = view.items.len();
        view.apply(&RunEvent::PluginReport {
            run: run(),
            plugin: "other".into(),
            body: serde_json::json!({"kind": "blocked"}),
        });
        assert_eq!(view.items.len(), before);
    }

    /// A call a tool makes through the loop, at any depth, makes no card:
    /// whatever its events, the transcript holds the model's calls only,
    /// in order, and each nested call shows on the card of the model's
    /// call it came from while that call runs, as it went.
    #[hegel::test(test_cases = 200)]
    fn nested_calls_make_no_cards(tc: hegel::TestCase) {
        use hegel::generators as gs;
        // (top-level card it falls under, depth 1 or 2, error?)
        let calls: Vec<(u8, bool, bool)> = tc.draw(
            gs::vecs(hegel::tuples!(
                gs::integers::<u8>().max_value(2),
                gs::booleans(),
                gs::booleans(),
            ))
            .max_size(12),
        );
        let ended: bool = tc.draw(gs::booleans());
        let mut view = view();
        for top in 0..3 {
            view.apply(&RunEvent::ToolStart {
                run: run(),
                call_id: format!("c{top}"),
                tool: "codemode".into(),
                args: json!({"code": "return 1"}),
                parent: None,
            });
        }
        let mut expected: Vec<Vec<(String, String, Option<bool>)>> =
            vec![Vec::new(); 3];
        for (n, (top, deep, error)) in calls.iter().enumerate() {
            let top = format!("c{top}");
            let parent = match (
                deep,
                expected[top[1..].parse::<usize>().unwrap()].first(),
            ) {
                (true, Some((first, _, _))) => first.clone(),
                _ => top.clone(),
            };
            let id = format!("{parent}/{n}");
            view.apply(&RunEvent::ToolStart {
                run: run(),
                call_id: id.clone(),
                tool: "read".into(),
                args: json!({"path": format!("f{n}")}),
                parent: Some(parent.clone()),
            });
            view.apply(&RunEvent::ToolUpdate {
                run: run(),
                call_id: id.clone(),
                partial: Arc::new(ToolOutput::text("so far")),
                parent: Some(parent.clone()),
            });
            if n % 2 == 0 {
                view.apply(&RunEvent::ToolEnd {
                    run: run(),
                    call_id: id.clone(),
                    output: Arc::new(ToolOutput::text(format!("out {n}"))),
                    is_error: *error,
                    parent: Some(parent.clone()),
                });
            }
            let i: usize = top[1..].parse().unwrap();
            expected[i].push((id, parent, (n % 2 == 0).then_some(*error)));
        }
        if ended {
            view.apply(&RunEvent::ToolEnd {
                run: run(),
                call_id: "c0".into(),
                output: Arc::new(ToolOutput::text("done")),
                is_error: false,
                parent: None,
            });
        }
        let cards: Vec<&ToolCard> = view
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Tool(card) => Some(&**card),
                _ => None,
            })
            .collect();
        let ids: Vec<&str> =
            cards.iter().map(|card| card.call_id.as_str()).collect();
        assert_eq!(ids, ["c0", "c1", "c2"]);
        for (i, card) in cards.iter().enumerate() {
            let nested: Vec<(String, String, Option<bool>)> = card
                .data
                .nested
                .iter()
                .map(|call| {
                    assert_eq!(call.updates, 1);
                    assert_eq!(call.partial.as_deref(), Some("so far"));
                    (
                        call.id.clone(),
                        call.parent.clone(),
                        call.result.as_ref().map(|result| result.error),
                    )
                })
                .collect();
            if ended && i == 0 {
                // Its result is the record now, as in a stored run.
                assert!(nested.is_empty());
                assert_eq!(
                    card.state,
                    ToolState::Done {
                        summary: Some("1 line".into())
                    }
                );
            } else {
                assert_eq!(nested, expected[i]);
                assert_eq!(card.state, ToolState::Running);
            }
        }
        // The Events tab lists them apart from the model's calls.
        let tool_starts = view
            .log
            .iter()
            .filter(|line| line.kind == "ToolStart")
            .count();
        let nested_starts = view
            .log
            .iter()
            .filter(|line| line.kind == "NestedStart")
            .count();
        assert_eq!((tool_starts, nested_starts), (3, calls.len()));
    }

    /// A plugin's state writes fold alike live and from a stored run's
    /// records.
    #[test]
    fn codemode_store_folds_live_and_from_history() {
        test_fixtures::install();
        let record = json!({ "set": { "a": 1, "b": [2] }, "delete": [] });
        let deleted = json!({ "set": {}, "delete": ["a"] });
        let mut live = view();
        for body in [&record, &deleted] {
            live.apply(&RunEvent::PluginReport {
                run: run(),
                plugin: FAKE_STORE.into(),
                body: body.clone(),
            });
        }
        let stored = RunView::from_timeline(
            run(),
            "retry-after",
            "coder",
            "gpt-5.5",
            &[record, deleted].map(|body| Stored::Record {
                plugin: FAKE_STORE.into(),
                body,
            }),
        );
        let state = |view: &RunView| -> FakeStoreState {
            serde_json::from_value(
                view.plugin_states[FAKE_STORE].json().clone(),
            )
            .unwrap()
        };
        assert_eq!(state(&live), state(&stored));
        assert_eq!(
            state(&live).store,
            [("b".to_owned(), json!([2]))].into_iter().collect()
        );
    }

    /// A verdict folded afresh, as a fork inherits it, still names the
    /// package that blocked the call, and places no anchor.
    #[test]
    fn a_restated_verdict_names_its_plugin() {
        test_fixtures::install();
        let mut view = view();
        view.apply(&RunEvent::ToolStart {
            run: run(),
            call_id: "c1".into(),
            tool: "exec_command".into(),
            args: json!({"cmd": "rm -rf /"}),
            parent: None,
        });
        let anchors = view.items.len();
        let body = serde_json::to_value(FakeViewRecord::Mark {
            call: "c1".into(),
            mark: CardMark::Blocked {
                reason: "rule R1".into(),
                by: Some("rules".into()),
            },
        })
        .unwrap();
        view.restate(FAKE_VIEW, &[body]);
        let card = view.tool("c1").unwrap();
        assert!(matches!(
            &card.state,
            ToolState::Blocked { plugin, reason }
                if plugin == "rules" && reason == "rule R1"
        ));
        assert_eq!(view.items.len(), anchors);
        assert!(card.anchors.is_empty());
    }

    /// A plugin's verdict on a nested call marks its row on the card it
    /// shows on, not the card: the script may catch the refusal. A
    /// context rewrite cannot drop it.
    #[test]
    fn a_nested_calls_verdict_marks_its_row() {
        test_fixtures::install();
        let mut view = view();
        view.apply(&RunEvent::ToolStart {
            run: run(),
            call_id: "c1".into(),
            tool: "codemode".into(),
            args: json!({"code": "tools.exec_command({ cmd = 'rm -rf /' })"}),
            parent: None,
        });
        view.apply(&RunEvent::ToolStart {
            run: run(),
            call_id: "c1/1".into(),
            tool: "exec_command".into(),
            args: json!({"cmd": "rm -rf /"}),
            parent: Some("c1".into()),
        });
        view.apply(&fake_view_report(FakeViewRecord::Mark {
            call: "c1/1".into(),
            mark: CardMark::Blocked {
                reason: "rule R1".into(),
                by: Some("rules".into()),
            },
        }));
        let card = view.tool("c1").unwrap();
        assert_eq!(card.state, ToolState::Running);
        let marks: Vec<_> = card.data.marks_of("c1/1").collect();
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].plugin, FAKE_VIEW);
        assert!(matches!(marks[0].mark, CardMark::Blocked { .. }));
        {
            use heiko_ui_plugin::RunCx as _;
            let mut folding = Folding {
                view: &mut view,
                plugin: FAKE_VIEW,
                anchors: true,
                effects: Vec::new(),
            };
            assert!(!folding.dropped("c1/1", Dropped::Result));
        }
        assert_eq!(view.tool("c1").unwrap().dropped, None);
        // The script ends: the mark stays, as history places it again.
        view.apply(&RunEvent::ToolEnd {
            run: run(),
            call_id: "c1".into(),
            output: Arc::new(ToolOutput::text("Script completed")),
            is_error: false,
            parent: None,
        });
        let card = view.tool("c1").unwrap();
        assert!(card.data.nested.is_empty());
        assert_eq!(card.data.marks_of("c1/1").count(), 1);
    }

    /// Text however it streams in, split anywhere, shows as the text in
    /// one delta would; and what shows is, in order, one text for each
    /// stretch of text between the tool calls, the stretch's pieces
    /// joined, and a card for each call: pieces join until something
    /// else happens.
    #[hegel::test]
    fn text_split_anywhere_shows_as_one_delta(tc: hegel::TestCase) {
        use hegel::generators as gs;
        // Text, or a tool starting (`None`).
        let parts: Vec<Option<String>> = tc
            .draw(gs::vecs(gs::optional(gs::text().max_size(12))).max_size(6));
        let tool = |n: usize| RunEvent::ToolStart {
            run: run(),
            call_id: format!("c{n}"),
            tool: Arc::from("read"),
            args: json!({ "path": "src/lib.rs" }),
            parent: None,
        };
        let text = |delta: &str| RunEvent::TextDelta {
            run: run(),
            parent: None,
            delta: delta.into(),
        };
        let (mut whole, mut split) = (view(), view());
        for (n, part) in parts.iter().enumerate() {
            let Some(part) = part else {
                whole.apply(&tool(n));
                split.apply(&tool(n));
                continue;
            };
            whole.apply(&text(part));
            // Cut at char boundaries, some pieces empty.
            let bounds: Vec<usize> = (0..=part.len())
                .filter(|at| part.is_char_boundary(*at))
                .collect();
            let mut cuts =
                tc.draw(gs::vecs(gs::sampled_from(bounds)).max_size(4));
            cuts.sort();
            let mut from = 0;
            for cut in cuts.into_iter().chain([part.len()]) {
                split.apply(&text(&part[from..cut]));
                from = cut;
            }
        }
        assert_eq!(split.items, whole.items);
        // The shape the transcript should have, from the parts alone.
        let mut expected: Vec<(bool, String)> = Vec::new();
        for (n, part) in parts.iter().enumerate() {
            match (part, expected.last_mut()) {
                (Some(part), Some((true, text))) => text.push_str(part),
                (Some(part), _) => expected.push((true, part.clone())),
                (None, _) => expected.push((false, format!("c{n}"))),
            }
        }
        let shown: Vec<(bool, String)> = whole
            .items
            .iter()
            .map(|item| match item {
                Item::Text(text) => (true, text.clone()),
                Item::Tool(card) => (false, card.call_id.clone()),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(shown, expected, "{parts:?}");
    }

    #[test]
    fn an_edit_shows_its_diff() {
        let mut view = view();
        view.apply(&RunEvent::ToolStart {
            run: run(),
            call_id: "c1".into(),
            tool: Arc::from("edit"),
            args: json!({ "path": "retry.rs", "edits": [] }),
            parent: None,
        });
        view.apply(&RunEvent::ToolEnd {
            run: run(),
            call_id: "c1".into(),
            output: Arc::new(ToolOutput {
                details: Some(json!({
                    "diff": "--- a\n+++ b\n@@ -1 +1,2 @@\n-old\n+new\n+more\n",
                })),
                ..ToolOutput::text("Successfully replaced 1 block(s).")
            }),
            is_error: false,
            parent: None,
        });
        let card = view.tool("c1").expect("card");
        assert_eq!(card.summary, "retry.rs");
        assert!(matches!(card.state, ToolState::Done { .. }));
        // The diff the tool result carried is preserved on the card's details.
        let diff = card
            .data
            .result
            .as_ref()
            .and_then(|result| result.details.as_ref())
            .and_then(|details| details.get("diff"))
            .and_then(Value::as_str)
            .expect("a diff");
        let lines = heiko_ui_data::diff::parse(diff);
        assert_eq!(heiko_ui_data::diff::stat(&lines), "+2 −1");
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].kind, DiffKind::Removed);
    }

    #[test]
    fn events_of_other_runs_only_touch_children() {
        let mut view = view();
        let child = RunId(Arc::from("r2"));
        view.apply(&RunEvent::RunStart {
            run: child.clone(),
            parent: Some(run()),
            agent: Arc::from("reviewer"),
            call: None,
        });
        view.apply(&RunEvent::TextDelta {
            run: child.clone(),
            parent: Some(run()),
            delta: "looks fine".into(),
        });
        view.apply(&RunEvent::RunEnd {
            run: child,
            parent: Some(run()),
            stop: StopReason::Stop,
            cost: 0.01,
        });
        assert!(view.items.is_empty());
        assert_eq!(view.children.len(), 1);
        assert_eq!(
            view.children[0].status,
            RunStatus::Finished(StopReason::Stop)
        );
    }

    #[test]
    fn usage_and_the_end_are_recorded() {
        let mut view = view();
        view.apply(&RunEvent::TurnEnd {
            run: run(),
            turn: 1,
            usage: Usage {
                input: 1_200,
                cache_read: 800,
                total_tokens: 2_300,
                cost: UsageCost {
                    total: 0.01,
                    ..UsageCost::default()
                },
                ..Usage::default()
            },
        });
        view.apply(&RunEvent::RunEnd {
            run: run(),
            parent: None,
            stop: StopReason::Stop,
            cost: 0.012,
        });
        assert_eq!(view.context.used, 2_000);
        assert_eq!(view.status, RunStatus::Finished(StopReason::Stop));
        assert!(matches!(
            view.items.last(),
            Some(Item::Stop {
                tokens: 2_300,
                turns: 1,
                ..
            })
        ));
    }

    /// A call's arguments read as the first that says something: a
    /// command, a process typed to (with what was typed, escaped), a
    /// pattern and path as grep and find have them, an id and title,
    /// then a query, task, id or title alone. Every set of these keys is
    /// tried, with and without something typed; a value of another type
    /// counts as absent.
    #[test]
    fn grep_arguments_read_as_pattern_then_path() {
        const KEYS: [&str; 9] = [
            "cmd",
            "process_id",
            "chars",
            "pattern",
            "path",
            "id",
            "title",
            "query",
            "task",
        ];
        let value = |key: &str, typed: &str| match key {
            "cmd" => json!("cargo test"),
            "process_id" => json!(3),
            "chars" => json!(typed),
            "pattern" => json!("retry"),
            "path" => json!("src"),
            "id" => json!("n-1"),
            "title" => json!("Notes"),
            "query" => json!("rerank"),
            _ => json!("write docs"),
        };
        for typed in ["y\n", ""] {
            for set in 0..1u32 << KEYS.len() {
                let has = |key: &str| {
                    set & 1 << KEYS.iter().position(|k| *k == key).unwrap() != 0
                };
                let args: serde_json::Map<String, Value> = KEYS
                    .iter()
                    .filter(|key| has(key))
                    .map(|key| ((*key).to_owned(), value(key, typed)))
                    .collect();
                let expected = if has("cmd") {
                    "cargo test".to_owned()
                } else if has("process_id") {
                    if has("chars") && !typed.is_empty() {
                        "#3 ← y\\n".to_owned()
                    } else {
                        "#3".to_owned()
                    }
                } else if has("pattern") && has("path") {
                    "\"retry\" src".to_owned()
                } else if has("pattern") {
                    "\"retry\"".to_owned()
                } else if has("path") {
                    "src".to_owned()
                } else if has("id") && has("title") {
                    "n-1 · Notes".to_owned()
                } else if has("query") {
                    "rerank".to_owned()
                } else if has("task") {
                    "write docs".to_owned()
                } else if has("id") {
                    "n-1".to_owned()
                } else if has("title") {
                    "Notes".to_owned()
                } else {
                    String::new()
                };
                let args = Value::Object(args);
                assert_eq!(summarize_args(&args), expected, "{args}");
            }
        }
        // Another type is no value: a process id written as text, a
        // number for a path.
        assert_eq!(
            summarize_args(
                &json!({ "process_id": "3", "path": 7, "query": "q" })
            ),
            "q"
        );
    }

    #[test]
    fn stored_runs_get_a_marker_after_each_turn() {
        let user: Message = serde_json::from_value(json!({
            "role": "user", "content": "go", "timestamp": 0
        }))
        .unwrap();
        let reply = |text: &str| -> Message {
            serde_json::from_value(json!({
                "role": "assistant",
                "content": [{"type": "text", "text": text}],
                "api": "responses", "provider": "openai", "model": "m",
                "usage": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0,
                          "totalTokens": 0,
                          "cost": {"input": 0, "output": 0, "cacheRead": 0,
                                   "cacheWrite": 0, "total": 0}},
                "stopReason": "stop", "timestamp": 0
            }))
            .unwrap()
        };
        let view = RunView::from_messages(
            run(),
            "t",
            "a",
            "m",
            &[user, reply("one"), reply("two")],
        );
        let markers: Vec<u32> = view
            .items
            .iter()
            .filter_map(|item| match item {
                Item::TurnEnd { turn } => Some(*turn),
                _ => None,
            })
            .collect();
        assert_eq!(markers, [1, 2]);
        assert_eq!(view.turn, 2);
    }

    #[test]
    fn context_parts_split_the_models_count() {
        let mut view = RunView::new(run(), "t", "a", "gpt-6-sol");
        view.items.push(Item::User("x".repeat(400)));
        view.items.push(Item::Text("y".repeat(400)));
        let mut card = ToolCard {
            call_id: "c1".into(),
            tool: "read".into(),
            summary: String::new(),
            state: ToolState::Done { summary: None },
            data: Arc::new(CallData {
                args: json!({"path": "a.rs"}),
                ..CallData::default()
            }),
            dropped: None,
            cut: None,
            anchors: Vec::new(),
            size: 0,
        };
        let args = card.args().to_string().len();
        card.size = args + 4_000;
        view.items.push(Item::Tool(Box::new(card.clone())));
        view.context.used = 5_000;
        let parts = view.context_parts().unwrap();
        assert_eq!(parts.results, 1_000);
        assert_eq!(parts.conversation, 200 + args.div_ceil(4) as u64);
        assert_eq!(parts.fixed + parts.conversation + parts.results, 5_000);

        // A dropped result counts only its call.
        card.dropped = Some(Dropped::Result);
        view.items[2] = Item::Tool(Box::new(card));
        assert_eq!(view.context_parts().unwrap().results, 0);

        // A summary replaced what came before it; an estimate over the
        // count is scaled down to it.
        view.items.push(Item::Rewrite {
            plugin: "fake-compaction".into(),
            tokens: Some((5_000, 100)),
            key: None,
            idle: false,
            model_edited: false,
        });
        view.items.push(Item::Text("z".repeat(800)));
        view.context.used = 100;
        let parts = view.context_parts().unwrap();
        assert_eq!((parts.fixed, parts.conversation), (0, 100));
    }

    /// The names of `plugin`'s rewrites in `view`, in order.
    fn rewrite_keys(view: &RunView, plugin: &str) -> Vec<Option<String>> {
        view.items
            .iter()
            .filter_map(|item| match item {
                Item::Rewrite {
                    plugin: by, key, ..
                } if by == plugin => Some(key.clone()),
                _ => None,
            })
            .collect()
    }

    fn unnamed(plugin: &str) -> Item {
        Item::Rewrite {
            plugin: plugin.into(),
            tokens: None,
            key: None,
            idle: false,
            model_edited: false,
        }
    }

    #[test]
    fn model_context_rewrite_sets_model_edited_flag() {
        let mut view = RunView::new(RunId("r".into()), "t", "a", "m");
        view.apply(&RunEvent::ContextRewritten {
            run: RunId("r".into()),
            plugin: "context-mirror".into(),
            tokens_before: 20_000,
            tokens_after: 5_800,
            trigger: Trigger::Model,
        });
        assert!(matches!(
            view.items.last(),
            Some(Item::Rewrite {
                tokens: Some((20_000, 5_800)),
                idle: false,
                model_edited: true,
                ..
            })
        ));
    }

    /// History placed `rewrites` of the plugin among another's, then
    /// folds `names` of them oldest first: each name goes to the oldest
    /// not named yet, the other plugin's are left alone, and a name with
    /// no rewrite left waits for the next one the run makes.
    #[hegel::test(test_cases = 200)]
    fn stored_rewrites_are_named_oldest_first(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let mut view = view();
        let order: Vec<bool> = tc.draw(gs::vecs(gs::booleans()).max_size(8));
        for ours in &order {
            view.items
                .push(unnamed(if *ours { "ours" } else { "theirs" }));
        }
        let rewrites = order.iter().filter(|ours| **ours).count();
        let names: usize = tc.draw(gs::integers().max_value(rewrites + 2));
        for n in 0..names {
            view.apply_fold_effects(
                "ours",
                None,
                &[FoldEffect::Rewrite {
                    key: format!("rewrite-{n}"),
                }],
            );
        }
        let keys = rewrite_keys(&view, "ours");
        for (n, key) in keys.iter().enumerate() {
            let expected = (n < names).then(|| format!("rewrite-{n}"));
            assert_eq!(key, &expected, "{keys:?}");
        }
        assert!(
            rewrite_keys(&view, "theirs").iter().all(Option::is_none),
            "another plugin's rewrites keep no name"
        );
        let pending = view.pending_rewrites.get("ours").cloned();
        let expected =
            (names > rewrites).then(|| format!("rewrite-{}", names - 1));
        assert_eq!(pending, expected);
    }

    /// Pin the bug: two stored rewrites of one plugin, folded oldest
    /// first, took each other's names, the second name waiting for a
    /// rewrite that never came.
    #[test]
    fn two_stored_rewrites_keep_their_own_names() {
        let mut view = view();
        view.items.push(unnamed("ours"));
        view.items.push(unnamed("ours"));
        for key in ["rewrite-0", "rewrite-1"] {
            view.apply_fold_effects(
                "ours",
                None,
                &[FoldEffect::Rewrite { key: key.into() }],
            );
        }
        assert_eq!(
            rewrite_keys(&view, "ours"),
            [Some("rewrite-0".into()), Some("rewrite-1".into())]
        );
        assert!(view.pending_rewrites.is_empty());
    }

    /// Pin: event log lines show tokens and stop reason, never dollar
    /// amounts or any cost representation (subscription plan invariant).
    #[test]
    fn event_log_never_shows_dollar_amounts() {
        let log_for_cost = |cost: f64| {
            let mut view = view();
            view.apply(&RunEvent::TurnEnd {
                run: run(),
                turn: 1,
                usage: Usage {
                    input: 1200,
                    output: 340,
                    cost: UsageCost {
                        input: cost * 0.6,
                        output: cost * 0.4,
                        total: cost,
                        ..UsageCost::default()
                    },
                    ..Usage::default()
                },
            });
            view.apply(&RunEvent::RunEnd {
                run: run(),
                parent: None,
                stop: StopReason::Stop,
                cost,
            });
            view.log
        };

        let log_zero = log_for_cost(0.0);
        let log_paid = log_for_cost(1.25);
        let log_large = log_for_cost(9876.54);

        let entries: Vec<(&str, &str)> = log_paid
            .iter()
            .map(|line| (line.kind.as_ref(), line.text.as_str()))
            .collect();
        assert_eq!(
            entries,
            vec![("Usage", "in 1k out 340"), ("RunEnd", "Stop")],
            "event log must include exact Usage and RunEnd lines without cost"
        );
        assert_eq!(
            log_paid, log_zero,
            "simulated cost must not alter event log entries"
        );
        assert_eq!(
            log_large, log_zero,
            "simulated cost must not alter event log entries"
        );
        assert!(
            log_paid.iter().all(|line| !line.text.contains('$')),
            "event log must not display dollars: {log_paid:?}"
        );
    }

    /// Property: for any token counts, stop reason, and simulated cost,
    /// the event log emits both Usage and RunEnd lines and is completely
    /// invariant to cost.
    #[hegel::test(test_cases = 100)]
    fn event_log_usage_and_stop_are_invariant_to_cost(tc: hegel::TestCase) {
        use hegel::generators::{self as gs, Generator as _};
        use heiko_agent::event::LimitKind;

        let input = tc.draw(gs::integers::<u64>().max_value(2_000_000));
        let output = tc.draw(gs::integers::<u64>().max_value(2_000_000));
        let stop = tc.draw(
            gs::sampled_from(vec![
                StopReason::Stop,
                StopReason::Limit(LimitKind::Turns),
                StopReason::Limit(LimitKind::Tokens),
                StopReason::Limit(LimitKind::Time),
                StopReason::Cancelled,
                StopReason::Error("provider timeout".into()),
            ])
            .print_as_debug(),
        );
        let cost_a =
            f64::from(tc.draw(gs::integers::<u32>().max_value(100_000)))
                / 100.0;
        let cost_b =
            f64::from(tc.draw(gs::integers::<u32>().max_value(100_000)))
                / 100.0;

        let run_with_cost = |cost: f64| {
            let mut view = view();
            view.apply(&RunEvent::TurnEnd {
                run: run(),
                turn: 1,
                usage: Usage {
                    input,
                    output,
                    cost: UsageCost {
                        input: cost * 0.5,
                        output: cost * 0.5,
                        total: cost,
                        ..UsageCost::default()
                    },
                    ..Usage::default()
                },
            });
            view.apply(&RunEvent::RunEnd {
                run: run(),
                parent: None,
                stop: stop.clone(),
                cost,
            });
            view.log
        };

        let log_a = run_with_cost(cost_a);
        let log_b = run_with_cost(cost_b);
        assert_eq!(log_a, log_b, "cost must not affect event log");
        assert_eq!(log_a.len(), 2);
        assert_eq!(log_a[0].kind, "Usage");
        assert_eq!(
            log_a[0].text,
            format!("in {} out {}", tokens(input), tokens(output))
        );
        assert_eq!(log_a[1].kind, "RunEnd");
        assert_eq!(log_a[1].text, format!("{stop:?}"));
        assert!(log_a.iter().all(|line| !line.text.contains('$')));
    }

    /// A background command's process (ADR 0038), as these tests run it:
    /// the call that started it, its process id and its command.
    fn build(n: usize) -> (String, i64, String) {
        let process = [3, 5, 7, 9][n];
        (format!("bg{n}"), process, format!("nix build .#target{n}"))
    }

    /// The note heiko wakes the run with as `process` ends: the model's.
    fn note(process: i64, cmd: &str, code: i64) -> String {
        format!(
            "Process {process} (`{cmd}`) exited with code {code}. \
             write_stdin with process_id {process} reads its output."
        )
    }

    fn later_end(n: usize, code: i64) -> heiko_ui_plugin::LaterEnd {
        let (call, process, _) = build(n);
        heiko_ui_plugin::LaterEnd {
            call,
            details: json!({"term": {"status": "exited", "exitCode": code,
                "elapsedMs": 12_400, "process": process}}),
        }
    }

    fn ended(n: usize, code: i64) -> heiko_ui_plugin::Later {
        heiko_ui_plugin::Later::Ended(later_end(n, code).details)
    }

    fn stored(value: Value) -> Stored {
        Stored::Message(serde_json::from_value(value).unwrap())
    }

    fn assistant(content: Value, stop: &str) -> Stored {
        let usage = json!({"input": 0, "output": 0, "cacheRead": 0,
            "cacheWrite": 0, "totalTokens": 0,
            "cost": {"input": 0, "output": 0, "cacheRead": 0,
                     "cacheWrite": 0, "total": 0}});
        stored(json!({
            "role": "assistant", "content": content, "api": "responses",
            "provider": "openai", "model": "m", "usage": usage,
            "stopReason": stop, "timestamp": 0
        }))
    }

    fn said(text: &str) -> Stored {
        stored(json!({"role": "user", "content": text, "timestamp": 0}))
    }

    /// How a background command ended, and how heiko told the run: in a
    /// turn of its own, steered into the turn going on, or not at all,
    /// as a call read the end to the model.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Told {
        Turn,
        Steered,
        Read,
    }

    /// A run that started `builds` background commands, live and as the
    /// store keeps it; then `ends`, in their order, each told as it says.
    fn builds_end(
        builds: usize,
        ends: &[(usize, i64, Told)],
    ) -> (RunView, RunView) {
        let mut live = view();
        live.push_user("watch the builds");
        let mut timeline = vec![said("watch the builds")];
        let details = |process: i64| {
            json!({"term": {"status": "running", "exitCode": null,
                "process": process}})
        };
        for n in 0..builds {
            let (call, process, cmd) = build(n);
            let args = json!({"cmd": cmd, "notify": true});
            live.apply(&RunEvent::ToolStart {
                run: run(),
                call_id: call.as_str().into(),
                tool: "exec_command".into(),
                args: args.clone(),
                parent: None,
            });
            let text = format!("process {process} is still running");
            live.apply(&RunEvent::ToolEnd {
                run: run(),
                call_id: call.as_str().into(),
                output: Arc::new(ToolOutput {
                    details: Some(details(process)),
                    ..ToolOutput::text(&text)
                }),
                is_error: false,
                parent: None,
            });
            timeline.push(assistant(
                json!([{"type": "toolCall", "id": call,
                        "name": "exec_command", "arguments": args}]),
                "toolUse",
            ));
            timeline.push(stored(json!({
                "role": "toolResult", "toolCallId": call,
                "toolName": "exec_command",
                "content": [{"type": "text", "text": text}],
                "details": details(process),
                "isError": false, "timestamp": 0
            })));
        }
        // What a steered run reads at its turn's end comes after the
        // record heiko stores as it steers it.
        let mut unread = Vec::new();
        for &(n, code, told) in ends {
            let ended = later_end(n, code);
            let (_, process, cmd) = build(n);
            let text = note(process, &cmd, code);
            let prompt = (told != Told::Read).then(|| text.clone());
            timeline.push(Stored::Record {
                plugin: HEIKO_MESSAGE_RECORD.into(),
                body: match &prompt {
                    Some(prompt) => json!({"prompt": prompt, "ended": ended}),
                    None => json!({"ended": ended}),
                },
            });
            match told {
                Told::Turn => {
                    live.call_ended(&ended, None);
                    timeline.push(said(&text));
                }
                Told::Steered => {
                    live.call_ended(&ended, Some(text.clone()));
                    unread.push(text);
                }
                Told::Read => {
                    live.call_ended(&ended, None);
                }
            }
        }
        for text in unread {
            live.apply(&RunEvent::Steered {
                run: run(),
                text: text.clone(),
                request: None,
            });
            timeline.push(said(&text));
        }
        timeline
            .push(assistant(json!([{"type": "text", "text": "ok"}]), "stop"));
        live.end_turn();
        let stored = RunView::from_timeline(
            run(),
            "retry-after",
            "coder",
            "gpt-5.5",
            &timeline,
        );
        (live, stored)
    }

    /// Each card's later end, by call.
    fn ends_of(
        view: &RunView,
    ) -> Vec<(String, Option<heiko_ui_plugin::Later>)> {
        view.items
            .iter()
            .filter_map(|item| match item {
                Item::Tool(card) => {
                    Some((card.call_id.clone(), card.data.later.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// The messages the transcript draws, the person's and heiko's.
    fn messages(view: &RunView) -> Vec<&Item> {
        view.items
            .iter()
            .filter(|item| matches!(item, Item::User(_) | Item::Heiko(_)))
            .collect()
    }

    /// Background commands end in any order, each told to the run in a
    /// turn of heiko's, steered into a turn going on, or read to it by a
    /// call. Live, rebuilt from the store and on a phone (the view as it
    /// goes over the wire): no message stands for an end, each end is in
    /// the card of the call that started its process and in no other,
    /// and every card holds the same.
    #[hegel::test(test_cases = 300)]
    fn a_command_ends_in_its_call_live_stored_and_on_a_phone(
        tc: hegel::TestCase,
    ) {
        use hegel::generators::{self as gs, Generator as _};
        let builds = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
        let mut order: Vec<usize> = (0..builds).collect();
        // Any order, any subset.
        for at in (1..order.len()).rev() {
            let to = tc.draw(gs::integers::<usize>().max_value(at));
            order.swap(at, to);
        }
        let how_many = tc.draw(gs::integers::<usize>().max_value(builds));
        let ends: Vec<(usize, i64, Told)> = order[..how_many]
            .iter()
            .map(|&n| {
                let code = tc.draw(gs::sampled_from(vec![0_i64, 1, 101]));
                let told = tc.draw(
                    gs::sampled_from(vec![
                        Told::Turn,
                        Told::Steered,
                        Told::Read,
                    ])
                    .print_as_debug(),
                );
                (n, code, told)
            })
            .collect();
        let (live, stored) = builds_end(builds, &ends);
        let phone: RunView =
            serde_json::from_value(serde_json::to_value(&live).unwrap())
                .unwrap();
        for view in [&live, &stored, &phone] {
            assert_eq!(
                messages(view),
                [&Item::User("watch the builds".into())],
                "{ends:?}"
            );
            for (call, later) in ends_of(view) {
                let n: usize = call[2..].parse().unwrap();
                let end = ends.iter().find(|(ended, ..)| *ended == n);
                assert_eq!(
                    later,
                    end.map(|&(n, code, _)| ended(n, code)),
                    "{call}: {ends:?}"
                );
            }
        }
        assert_eq!(ends_of(&live), ends_of(&stored));
        assert_eq!(ends_of(&live), ends_of(&phone));
        assert!(live.unread_ends.is_empty());
    }

    /// The person's case: two background nix builds, processes 3 and 5,
    /// each ending while the run is idle (a turn of heiko's) and while it
    /// works (steered). Neither shows as a message, live or rebuilt, and
    /// each shows in its own call's row.
    #[test]
    fn two_nix_builds_end_in_their_rows() {
        for told in [Told::Turn, Told::Steered] {
            let ends = [(1, 1, told), (0, 0, told)];
            let (live, stored) = builds_end(2, &ends);
            for view in [&live, &stored] {
                assert_eq!(
                    messages(view),
                    [&Item::User("watch the builds".into())]
                );
                assert_eq!(
                    ends_of(view),
                    [
                        ("bg0".into(), Some(ended(0, 0))),
                        ("bg1".into(), Some(ended(1, 1))),
                    ]
                );
            }
        }
    }

    /// Pinned: heiko kept one word of its next message, so two ends
    /// stored before the run read either (two steers in one turn) left
    /// the first drawn as the person's message once rebuilt.
    #[test]
    fn two_ends_stored_before_either_is_read_draw_neither() {
        let (_, stored) =
            builds_end(2, &[(0, 0, Told::Steered), (1, 1, Told::Steered)]);
        assert_eq!(messages(&stored), [&Item::User("watch the builds".into())]);
    }

    /// Pinned: heiko started a turn on a command's end as the person's
    /// (`resume`), so the stored run drew the note as their message.
    /// Now its record comes first and draws it nowhere.
    #[test]
    fn a_turn_heiko_starts_on_an_end_is_not_the_persons() {
        let (_, stored) = builds_end(1, &[(0, 0, Told::Turn)]);
        assert!(
            !stored
                .items
                .iter()
                .any(|item| matches!(item, Item::User(text) if text.contains("Process 3")))
        );
    }

    /// heiko started again: what the calls left going ended with the
    /// heiko before, and a card no end reached says so; one an end
    /// reached keeps it.
    #[test]
    fn work_left_going_ends_with_the_heiko_before() {
        let (mut stored, _) = builds_end(2, &[(0, 0, Told::Turn)]);
        stored.outlived_its_work();
        assert_eq!(
            ends_of(&stored),
            [
                ("bg0".into(), Some(ended(0, 0))),
                ("bg1".into(), Some(heiko_ui_plugin::Later::Unseen)),
            ]
        );
    }

    /// Resumed turns that reuse provider `call_id`s (such as `call_1` /
    /// `call_2`) never mutate earlier completed cards on `ToolUpdate`,
    /// `ToolEnd`, nested calls, or `LaterEnd`, and live `RunView::apply`
    /// matches `RunView::from_timeline` and wire roundtrip card for card.
    #[hegel::test(test_cases = 200)]
    fn colliding_call_ids_preserve_earlier_cards_and_match_timeline(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        #[derive(Debug, Clone, PartialEq)]
        struct CardSnap {
            call_id: String,
            tool: String,
            args: Value,
            result: Option<String>,
            state: ToolState,
            later: Option<heiko_ui_plugin::Later>,
        }
        let snaps = |v: &RunView| -> Vec<CardSnap> {
            v.items
                .iter()
                .filter_map(|item| match item {
                    Item::Tool(card) => Some(CardSnap {
                        call_id: card.call_id.clone(),
                        tool: card.tool.clone(),
                        args: card.args().clone(),
                        result: card
                            .data
                            .result
                            .as_ref()
                            .map(|r| r.text.clone()),
                        state: card.state.clone(),
                        later: card.data.later.clone(),
                    }),
                    _ => None,
                })
                .collect()
        };

        let mut live = view();
        let mut timeline: Vec<Stored> = Vec::new();
        let mut proc_id = 10_i64;
        let turns = tc.draw(gs::integers::<usize>().min_value(2).max_value(4));

        for t in 0..turns {
            let prompt = format!("turn {t}");
            live.push_user(&prompt);
            timeline.push(said(&prompt));

            let prior = snaps(&live);
            let call_count =
                tc.draw(gs::integers::<usize>().min_value(1).max_value(2));
            let mut assistant_calls = Vec::new();
            let mut tool_results = Vec::new();
            let mut pending_ends: Vec<(String, i64, String, i64)> = Vec::new();

            for c in 0..call_count {
                // Intentionally collide across turns: every turn reuses
                // `call_1` and `call_2`.
                let call_id = format!("call_{}", c + 1);
                let kind =
                    tc.draw(gs::integers::<u8>().min_value(0).max_value(2));
                let is_error = tc.draw(gs::booleans());
                let (tool, args, out_text, details) = match kind {
                    0 => {
                        let args = json!({ "path": format!("f{t}_{c}.rs") });
                        let out = format!("read t{t} c{c}");
                        ("read", args, out, None)
                    }
                    1 => {
                        // Nested call under the colliding parent id.
                        let args =
                            json!({ "script": format!("return {t} + {c}") });
                        let out = format!("script t{t} c{c}");
                        ("codemode", args, out, None)
                    }
                    _ => {
                        proc_id += 1;
                        let cmd = format!("build-{t}-{c}");
                        let args = json!({ "cmd": cmd, "notify": true });
                        let out = format!("process {proc_id} is still running");
                        let details = Some(json!({
                            "term": {
                                "status": "running",
                                "exitCode": null,
                                "process": proc_id,
                            }
                        }));
                        if !is_error && tc.draw(gs::booleans()) {
                            let code =
                                if tc.draw(gs::booleans()) { 0 } else { 1 };
                            pending_ends.push((
                                call_id.clone(),
                                proc_id,
                                cmd,
                                code,
                            ));
                        }
                        ("exec_command", args, out, details)
                    }
                };

                live.apply(&RunEvent::ToolStart {
                    run: run(),
                    call_id: call_id.as_str().into(),
                    tool: tool.into(),
                    args: args.clone(),
                    parent: None,
                });

                if tc.draw(gs::booleans()) {
                    live.apply(&RunEvent::ToolUpdate {
                        run: run(),
                        call_id: call_id.as_str().into(),
                        partial: Arc::new(ToolOutput::text(format!(
                            "partial t{t} c{c}"
                        ))),
                        parent: None,
                    });
                }

                if kind == 1 {
                    let nested_id = format!("{call_id}/1");
                    live.apply(&RunEvent::ToolStart {
                        run: run(),
                        call_id: nested_id.as_str().into(),
                        tool: "read".into(),
                        args: json!({ "path": format!("nested_{t}_{c}.rs") }),
                        parent: Some(call_id.as_str().into()),
                    });
                    live.apply(&RunEvent::ToolEnd {
                        run: run(),
                        call_id: nested_id.as_str().into(),
                        output: Arc::new(ToolOutput::text(format!(
                            "nested out t{t} c{c}"
                        ))),
                        is_error: false,
                        parent: Some(call_id.as_str().into()),
                    });
                }

                live.apply(&RunEvent::ToolEnd {
                    run: run(),
                    call_id: call_id.as_str().into(),
                    output: Arc::new(ToolOutput {
                        details: details.clone(),
                        ..ToolOutput::text(&out_text)
                    }),
                    is_error,
                    parent: None,
                });

                assistant_calls.push(json!({
                    "type": "toolCall",
                    "id": call_id,
                    "name": tool,
                    "arguments": args,
                }));
                let mut res = json!({
                    "role": "toolResult",
                    "toolCallId": call_id,
                    "toolName": tool,
                    "content": [{ "type": "text", "text": out_text }],
                    "isError": is_error,
                    "timestamp": 0,
                });
                if let Some(d) = details {
                    res["details"] = d;
                }
                tool_results.push(stored(res));
            }

            timeline.push(assistant(Value::Array(assistant_calls), "toolUse"));
            timeline.extend(tool_results);

            // Any background command started in this turn that ends now
            // attaches to THIS turn's card, never an earlier turn's card.
            for (call_id, pid, cmd, code) in pending_ends {
                let ended = heiko_ui_plugin::LaterEnd {
                    call: call_id,
                    details: json!({
                        "term": {
                            "status": "exited",
                            "exitCode": code,
                            "elapsedMs": 100,
                            "process": pid,
                        }
                    }),
                };
                let text = note(pid, &cmd, code);
                timeline.push(Stored::Record {
                    plugin: HEIKO_MESSAGE_RECORD.into(),
                    body: json!({ "prompt": text, "ended": ended }),
                });
                live.call_ended(&ended, None);
                timeline.push(said(&text));
            }

            timeline.push(assistant(
                json!([{ "type": "text", "text": format!("done {t}") }]),
                "stop",
            ));
            live.end_turn();

            // Earlier turns' completed cards must be completely untouched.
            let after = snaps(&live);
            assert_eq!(
                &after[..prior.len()],
                &prior[..],
                "turn {t} mutated an earlier turn's card with colliding call_id"
            );
        }

        let rebuilt = RunView::from_timeline(
            run(),
            "retry-after",
            "coder",
            "gpt-5.5",
            &timeline,
        );
        let phone: RunView =
            serde_json::from_value(serde_json::to_value(&live).unwrap())
                .unwrap();

        assert_eq!(snaps(&live), snaps(&rebuilt));
        assert_eq!(snaps(&live), snaps(&phone));
    }
}
