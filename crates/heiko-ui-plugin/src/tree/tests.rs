use hegel::generators as gs;
use heiko_ui_client::plan::{Alignment, Spacing};
use serde_json::json;

use super::*;

#[test]
fn graph_heights_reach_the_plan_in_rems() {
    for rems in [4.0, 12.5, 16.0, 40.0] {
        let value = serde_json::json!({"piece":"graph","height":rems,"nodes":[],"edges":[]});
        let Node::Plan { root, .. } = Node::lower(&value, None) else {
            panic!()
        };
        let PlanNode::Graph { height, .. } = &root else {
            panic!()
        };
        assert_eq!(f64::from(*height), rems);
        let mut raw = serde_json::to_value(&root).unwrap();
        assert_eq!(PlanNode::decode(raw.clone()).unwrap(), root);
        raw["height"] = serde_json::json!(256);
        assert!(PlanNode::decode(raw).is_err());
    }
}

#[test]
fn a_piece_cannot_pick_a_different_plugin_or_submit_a_host_fetch() {
    let opts = PieceSource {
        plugin: "demo",
        action_prefix: "luau/",
        map_link: None,
        app_credentials: false,
        submit_action: None,
    };
    for local in [
        "luau/peer/accept",
        "luau-app/peer/grant",
        "luau-owner/peer/close",
    ] {
        let button = Node::lower(
            &json!({"piece": "button", "action": local}),
            Some(&opts),
        );
        let (_, bindings) = button.plan_parts().expect("button");
        assert!(
            matches!(bindings.values().next(), Some(Act::Plugin { action, .. })
            if action == &format!("luau/demo/{local}")),
            "{bindings:?}"
        );
    }
    let fetch =
        json!({"piece": "fetched", "key":"a", "fetch":{"plugin":"peer"}});
    for piece in [fetch.clone(), json!({"piece":"stack", "children":[fetch]})] {
        assert!(
            matches!(Node::lower(&piece, Some(&opts)), Node::Plan { fetches, .. } if fetches.is_empty())
        );
    }
}

#[test]
fn broken_links_have_no_navigation_binding() {
    for to in [
        Value::Null,
        json!(""),
        json!({"page":"  "}),
        json!({"plugin":"peer"}),
        json!({"page":"notes","params":{"x":7}}),
    ] {
        let button =
            Node::piece(&json!({"piece":"link","label":"Title","to":to}));
        assert!(
            matches!(button.plan_parts(),
            Some((PlanNode::Text{text, ..}, bindings)) if text == "Title" && bindings.is_empty()),
            "{button:?}"
        );
    }
}

#[test]
fn lower_qualifies_actions_and_links() {
    let piece = json!({
        "piece": "stack",
        "children": [
            { "piece": "button", "label": "Add", "action": "add", "args": { "n": 1 } },
            { "piece": "link", "label": "Open", "to": { "page": "details" } },
        ]
    });
    let opts = PieceSource {
        plugin: "demo",
        action_prefix: "luau/",
        map_link: None,
        app_credentials: false,
        submit_action: None,
    };
    let lowered = Node::lower(&piece, Some(&opts));
    let (_, bindings) = lowered.plan_parts().expect("plan");
    assert!(bindings.values().any(|act| matches!(
        act,
        Act::Plugin { action, .. } if action == "luau/demo/add"
    )));
    assert!(bindings.values().any(|act| matches!(
        act,
        Act::Navigate(link) if link.page == "details"
    )));
}

#[test]
fn card_preserves_nested_fetched_subtrees_as_mount_tokens() {
    let first = Node::Fetched {
        key: "settings-view/a".into(),
        fetch: json!({ "act": "settings_view", "plugin": "heiko-memory" }),
    };
    let second = Node::Fetched {
        key: "settings-view/b".into(),
        fetch: json!({ "act": "settings_view", "plugin": "heiko-compaction" }),
    };
    let wrapped = Node::stack([Node::card([first]), Node::card([second])]);
    let roundtripped: Node =
        serde_json::from_value(wrapped.value()).expect("json roundtrip");
    let Node::Plan { fetches, .. } = roundtripped else {
        panic!("expected Node::Plan");
    };
    assert_eq!(fetches.len(), 2);
    assert_eq!(fetches[&1].key, "settings-view/a");
    assert_eq!(fetches[&1].fetch["act"], "settings_view");
    assert_eq!(fetches[&2].key, "settings-view/b");
    assert_eq!(fetches[&2].fetch["plugin"], "heiko-compaction");
}

fn assert_valid_plan(node: &Node) -> &PlanNode {
    let (root, _) = node.plan_parts().expect("expected Node::Plan");
    heiko_ui_client::plan::Plan::new(
        root.clone(),
        heiko_ui_client::plan::Limits::default(),
    )
    .expect("lowered plan must satisfy Plan::new validation");
    root
}

#[test]
fn lower_rich_to_prose_and_num_to_badge() {
    let rich = Node::lower(
        &json!({ "piece": "rich", "text": "**bold** and `code`" }),
        None,
    );
    let root = assert_valid_plan(&rich);
    assert!(matches!(
        root,
        PlanNode::Prose { markdown, .. } if markdown == "**bold** and `code`"
    ));

    let num = Node::lower(&json!({ "piece": "num", "text": "21" }), None);
    let root = assert_valid_plan(&num);
    assert!(matches!(
        root,
        PlanNode::Badge { text, hot: false, .. } if text == "21"
    ));
}

#[test]
fn lower_spacer_sets_grow_true() {
    let spacer = Node::lower(&json!({ "piece": "spacer" }), None);
    let root = assert_valid_plan(&spacer);
    assert!(matches!(
        root,
        PlanNode::Styled {
            style: Style { grow: Some(true), .. },
            content,
        } if matches!(content.as_ref(), PlanNode::Text { text, .. } if text.is_empty())
    ));
}

#[test]
fn lower_header_uses_horizontal_row_with_spacer_before_actions() {
    let header = Node::lower(
        &json!({
            "piece": "header",
            "title": "Suggestions",
            "meta": [{ "piece": "num", "text": "2" }],
            "actions": [{ "piece": "button", "label": "Refresh", "action": "refresh" }]
        }),
        None,
    );
    let root = assert_valid_plan(&header);
    let PlanNode::Styled { style, content } = root else {
        panic!("expected styled row for header");
    };
    assert_eq!(style.align, Some(Alignment::Center));
    assert_eq!(style.spacing, Some(Spacing::Small));
    let PlanNode::Row { children, .. } = content.as_ref() else {
        panic!("expected Row inside header");
    };
    assert_eq!(children.len(), 4);
    assert!(matches!(
        &children[1],
        PlanNode::Badge { text, .. } if text == "2"
    ));
    assert!(matches!(
        &children[2],
        PlanNode::Styled {
            style: Style {
                grow: Some(true),
                ..
            },
            ..
        }
    ));
    assert!(matches!(
        &children[3],
        PlanNode::Styled { content, .. } if matches!(content.as_ref(), PlanNode::Button { label, .. } if label == "Refresh")
    ));
}

#[test]
fn lower_tabs_preserves_before_and_only_renders_active_tab_body() {
    let tabs = Node::lower(
        &json!({
            "piece": "tabs",
            "id": "mem-tabs",
            "before": [
                { "piece": "search", "id": "q", "placeholder": "Search memories" }
            ],
            "tabs": [
                { "label": "Wake view", "badge": "3", "children": [{ "piece": "text", "text": "wake-item" }] },
                { "label": "All memories", "badge": "10", "children": [{ "piece": "text", "text": "all-item" }] }
            ]
        }),
        None,
    );
    let root = assert_valid_plan(&tabs);
    let PlanNode::Stack { children, .. } = root else {
        panic!("expected Stack for tabs");
    };
    assert_eq!(children.len(), 2);
    let PlanNode::Styled { content, .. } = &children[0] else {
        panic!("expected styled Row for tab bar");
    };
    let PlanNode::Row {
        children: bar_children,
        ..
    } = content.as_ref()
    else {
        panic!("expected Row for tab bar");
    };
    assert_eq!(bar_children.len(), 3);
    assert!(matches!(&bar_children[0], PlanNode::Input { .. }));
    assert!(matches!(
        &bar_children[1],
        PlanNode::Styled {
            style: Style {
                variant: Some(ButtonVariant::Tab),
                selected: Some(true),
                badge: Some(b),
                ..
            },
            ..
        } if b == "3"
    ));
    assert!(matches!(
        &bar_children[2],
        PlanNode::Styled {
            style: Style {
                variant: Some(ButtonVariant::Tab),
                selected: None,
                badge: Some(b),
                ..
            },
            ..
        } if b == "10"
    ));
    assert!(matches!(
        &children[1],
        PlanNode::Text { text, .. } if text == "wake-item"
    ));
}

#[test]
fn lower_table_uses_table_head_and_horizontal_body_rows_with_widths() {
    let table = Node::lower(
        &json!({
            "piece": "table",
            "head": ["Skill", "What it is for", "Files"],
            "widths": [2.2, 7, 1],
            "rows": [
                [
                    { "piece": "rich", "text": "**rust**" },
                    { "piece": "text", "text": "Write Rust code" },
                    { "piece": "num", "text": "3" }
                ]
            ]
        }),
        None,
    );
    let root = assert_valid_plan(&table);
    let PlanNode::Stack { children, .. } = root else {
        panic!("expected Stack for table");
    };
    assert_eq!(children.len(), 2);
    let PlanNode::Styled {
        style: head_style,
        content: head_content,
    } = &children[0]
    else {
        panic!("expected styled head row");
    };
    assert_eq!(head_style.surface, Some(Surface::TableHead));
    let PlanNode::Row {
        children: head_cells,
        ..
    } = head_content.as_ref()
    else {
        panic!("expected Row for table head");
    };
    assert_eq!(head_cells.len(), 3);

    let PlanNode::Styled {
        content: body_content,
        ..
    } = &children[1]
    else {
        panic!("expected styled body row");
    };
    let PlanNode::Row {
        children: body_cells,
        ..
    } = body_content.as_ref()
    else {
        panic!("expected horizontal Row for table body");
    };
    assert_eq!(body_cells.len(), 3);
    // Middle column has the largest width share (7), so no max_width cap.
    assert!(matches!(
        &body_cells[1],
        PlanNode::Styled {
            style: Style {
                grow: Some(true),
                max_width: None,
                ..
            },
            ..
        }
    ));
    // Narrow columns get a proportional max_width cap.
    assert!(matches!(
        &body_cells[0],
        PlanNode::Styled {
            style: Style {
                grow: Some(true),
                max_width: Some(_),
                ..
            },
            ..
        }
    ));
}

#[test]
fn lower_bars_lit_total_and_section_and_status_and_button_icon() {
    let bars =
        Node::lower(&json!({ "piece": "bars", "lit": 2, "total": 5 }), None);
    let root = assert_valid_plan(&bars);
    assert!(matches!(
        root,
        PlanNode::Styled {
            style: Style {
                meter: Some(m),
                grow: Some(true),
                ..
            },
            ..
        } if m == "2/5"
    ));

    let status = Node::lower(
        &json!({ "piece": "status", "state": "working", "count": null, "label": null }),
        None,
    );
    let root = assert_valid_plan(&status);
    assert!(matches!(
        root,
        PlanNode::Styled {
            style: Style { mark: Some(m), .. },
            ..
        } if m == "working"
    ));

    let section = Node::lower(
        &json!({
            "piece": "section",
            "id": "todo-band",
            "title": "",
            "open": true,
            "lead": [
                { "piece": "bars", "lit": 1, "total": 3 },
                { "piece": "num", "text": "1 of 3" }
            ],
            "children": [
                { "piece": "text", "text": "Step 1" }
            ]
        }),
        None,
    );
    let root = assert_valid_plan(&section);
    let PlanNode::Stack { children, .. } = root else {
        panic!("expected Stack for section");
    };
    assert_eq!(children.len(), 3);
    assert!(matches!(
        &children[0],
        PlanNode::Styled {
            style: Style { align: Some(Alignment::Center), .. },
            content,
        } if matches!(content.as_ref(), PlanNode::Row { children: lead, .. } if lead.len() == 3)
    ));
    assert!(matches!(&children[1], PlanNode::Rule { .. }));

    let btn = Node::lower(
        &json!({
            "piece": "button",
            "label": "All memories",
            "action": "heiko.open",
            "icon": "back"
        }),
        None,
    );
    let root = assert_valid_plan(&btn);
    assert!(matches!(
        root,
        PlanNode::Styled {
            style: Style { icon: Some(ic), .. },
            ..
        } if ic == "back"
    ));
}

#[test]
fn lower_handles_lenient_lua_wire_shapes_and_aliases() {
    // Empty Lua tables serialize as `{}` instead of `[]`.
    let stack = Node::piece(&json!({ "piece": "stack", "children": {} }));
    assert!(matches!(
        assert_valid_plan(&stack),
        PlanNode::Stack { children, .. } if children.is_empty()
    ));

    // Unknown / missing piece falls back to text -> label -> name.
    let unknown =
        Node::piece(&json!({ "piece": "future_widget", "label": "Hi" }));
    assert!(matches!(
        assert_valid_plan(&unknown),
        PlanNode::Text { text, .. } if text == "Hi"
    ));

    // Tone aliases and button kind aliases.
    let toned = Node::piece(
        &json!({ "piece": "toned", "text": "ok", "tone": "green", "mono": true }),
    );
    assert!(matches!(
        assert_valid_plan(&toned),
        PlanNode::Styled {
            style: Style {
                text: Some(TextHierarchy::Mono),
                tone: Some(GraphTone::Good),
                ..
            },
            ..
        }
    ));

    let plain_btn = Node::piece(
        &json!({ "piece": "button", "label": "   ", "kind": "plain", "action": "go" }),
    );
    assert!(matches!(
        assert_valid_plan(&plain_btn),
        PlanNode::Styled {
            style: Style { variant: Some(ButtonVariant::Secondary), .. },
            content,
        } if matches!(content.as_ref(), PlanNode::Button { label, .. } if label == "Action")
    ));

    // Segments with `picked` matching value and merging into args.
    let segs = Node::piece(&json!({
        "piece": "segments",
        "action": "pick",
        "args": { "scope": "all" },
        "picked": "b",
        "choices": [
            { "label": "A", "value": "a" },
            { "label": "B", "value": "b" }
        ]
    }));
    let PlanNode::Row { children, .. } = assert_valid_plan(&segs) else {
        panic!("expected Row for segments");
    };
    assert_eq!(children.len(), 2);
    assert!(matches!(
        &children[1],
        PlanNode::Styled {
            style: Style {
                variant: Some(ButtonVariant::Segment),
                selected: Some(true),
                ..
            },
            ..
        }
    ));

    // Tabs active by label and integer badge.
    let tabs = Node::piece(&json!({
        "piece": "tabs",
        "active": "Second",
        "tabs": [
            { "label": "First", "badge": 1, "children": [{ "piece": "text", "text": "one" }] },
            { "label": "Second", "badge": 2, "children": [{ "piece": "text", "text": "two" }] }
        ]
    }));
    let PlanNode::Stack { children, .. } = assert_valid_plan(&tabs) else {
        panic!("expected Stack for tabs");
    };
    assert!(matches!(
        &children[1],
        PlanNode::Text { text, .. } if text == "two"
    ));

    // Bars with `"lit": null` still renders a meter (0/20).
    let bars =
        Node::piece(&json!({ "piece": "bars", "lit": null, "look": "hot" }));
    assert!(matches!(
        assert_valid_plan(&bars),
        PlanNode::Styled {
            style: Style {
                tone: Some(GraphTone::Warn),
                meter: Some(m),
                ..
            },
            ..
        } if m == "0/20"
    ));
}

#[test]
fn lower_tier_1_2_3_components_to_valid_plans() {
    // Progress
    let progress = Node::piece(&json!({
        "piece": "progress",
        "value": 75,
        "label": "Quarter goal",
        "tone": "info"
    }));
    let PlanNode::Styled { content, .. } = assert_valid_plan(&progress) else {
        panic!("expected styled row for progress");
    };
    let PlanNode::Row { children, .. } = content.as_ref() else {
        panic!("expected Row for progress");
    };
    assert_eq!(children.len(), 3);
    assert!(matches!(
        &children[1],
        PlanNode::Styled {
            style: Style {
                meter: Some(m),
                tone: Some(GraphTone::Info),
                ..
            },
            ..
        } if m == "75/100"
    ));

    // Alert
    let alert = Node::piece(&json!({
        "piece": "alert",
        "tone": "warn",
        "title": "Follow-ups",
        "text": "2 deals overdue"
    }));
    assert!(matches!(
        assert_valid_plan(&alert),
        PlanNode::Styled {
            style: Style {
                surface: Some(Surface::Inset),
                ..
            },
            content,
        } if matches!(content.as_ref(), PlanNode::Stack { children, .. } if children.len() == 2)
    ));

    // Metric
    let metric = Node::piece(&json!({
        "piece": "metric",
        "label": "Pipeline",
        "value": "$142k",
        "delta": "+12%",
        "tone": "good"
    }));
    assert!(matches!(
        assert_valid_plan(&metric),
        PlanNode::Styled {
            style: Style { surface: Some(Surface::Card), .. },
            content,
        } if matches!(content.as_ref(), PlanNode::Stack { children, .. } if children.len() == 3)
    ));

    // Details
    let details = Node::piece(&json!({
        "piece": "details",
        "rows": [
            { "label": "Owner", "value": { "piece": "text", "text": "Milo" } },
            { "label": "Stage", "value": { "piece": "badge", "text": "Qualified", "hot": false } }
        ]
    }));
    let PlanNode::Stack { children, .. } = assert_valid_plan(&details) else {
        panic!("expected Stack for details");
    };
    assert_eq!(children.len(), 2);

    // Board with items + badge
    let board = Node::piece(&json!({
        "piece": "board",
        "columns": [
            {
                "title": "Lead",
                "badge": "1",
                "items": [
                    { "piece": "card", "children": [{ "piece": "button", "label": "Advance", "action": "advance" }] }
                ]
            },
            {
                "title": "Won",
                "items": []
            }
        ]
    }));
    let (_, bindings) = board.plan_parts().expect("board plan");
    assert_eq!(bindings.len(), 1);
    let PlanNode::Styled { content, .. } = assert_valid_plan(&board) else {
        panic!("expected styled row for board");
    };
    let PlanNode::Row { children, .. } = content.as_ref() else {
        panic!("expected Row for board");
    };
    assert_eq!(children.len(), 2);

    // Disclosure open vs closed preserves children and binds toggle action
    let closed = Node::piece(&json!({
        "piece": "disclosure",
        "title": "Notes",
        "open": false,
        "children": [{ "piece": "text", "text": "Hidden" }]
    }));
    let (_, closed_bindings) =
        closed.plan_parts().expect("closed disclosure plan");
    assert_eq!(closed_bindings.len(), 1);
    let PlanNode::Disclosure {
        title,
        open,
        children,
        ..
    } = assert_valid_plan(&closed)
    else {
        panic!("expected Disclosure for closed disclosure");
    };
    assert_eq!(title, "Notes");
    assert!(!open);
    assert_eq!(children.len(), 1);

    let opened = Node::piece(&json!({
        "piece": "disclosure",
        "title": "Notes",
        "open": true,
        "children": [{ "piece": "text", "text": "Visible" }]
    }));
    let PlanNode::Disclosure { open, children, .. } =
        assert_valid_plan(&opened)
    else {
        panic!("expected Disclosure for open disclosure");
    };
    assert!(open);
    assert_eq!(children.len(), 1);

    // Chart
    let chart = Node::piece(&json!({
        "piece": "chart",
        "kind": "bar",
        "title": "By Stage",
        "unit": "k",
        "series": [
            { "label": "Lead", "value": 40.0, "tone": "info" },
            { "label": "Won", "value": 100.0, "tone": "good" }
        ]
    }));
    let PlanNode::Stack { children, .. } = assert_valid_plan(&chart) else {
        panic!("expected Stack for chart");
    };
    assert_eq!(children.len(), 3);

    // Timeline
    let timeline = Node::piece(&json!({
        "piece": "timeline",
        "items": [
            {
                "date": "2026-12-20",
                "title": "Discovery call",
                "detail": "Budget confirmed",
                "badge": "Done",
                "tone": "good",
                "children": [{ "piece": "text", "text": "Next step: proposal" }]
            }
        ]
    }));
    let PlanNode::Stack { children, .. } = assert_valid_plan(&timeline) else {
        panic!("expected Stack for timeline");
    };
    assert_eq!(children.len(), 1);

    // Drawer binds toggle action and preserves nested button binding
    let drawer = Node::piece(&json!({
        "piece": "drawer",
        "trigger": "Inspect",
        "title": "Deal details",
        "kind": "plain",
        "children": [
            { "piece": "button", "label": "Close won", "action": "win" }
        ]
    }));
    let (_, drawer_bindings) = drawer.plan_parts().expect("drawer plan");
    assert_eq!(drawer_bindings.len(), 2);
    assert!(matches!(
        assert_valid_plan(&drawer),
        PlanNode::Drawer {
            trigger,
            title,
            children,
            ..
        } if trigger == "Inspect" && title == "Deal details" && children.len() == 1
    ));
}

/// Every word the plan shows: its text, its badges and its buttons.
fn words(node: &PlanNode, out: &mut Vec<String>) {
    match node {
        PlanNode::Styled { content, .. } => words(content, out),
        PlanNode::Stack { children, .. } | PlanNode::Row { children, .. } => {
            for child in children {
                words(child, out);
            }
        }
        PlanNode::Text { text, .. } | PlanNode::Badge { text, .. } => {
            out.push(text.clone());
        }
        PlanNode::Button { label, .. } => out.push(label.clone()),
        other => panic!("unexpected {other:?}"),
    }
}

/// A note showed its title twice, as text and as its link, and left out
/// its kind, its links and its age.
#[test]
fn a_note_says_each_part_once() {
    let note = json!({
        "piece": "note", "title": "#7 · Retry on 503", "pill": "stale",
        "links": "1 file", "age": "2 days ago", "text": "Honors the hint",
        "to": {"page": "notes", "params": {"note": "7"}}
    });
    let node = Node::lower(&note, None);
    let mut said = Vec::new();
    words(assert_valid_plan(&node), &mut said);
    assert_eq!(
        said,
        [
            "#7 · Retry on 503",
            "stale",
            "1 file",
            "2 days ago",
            "Honors the hint"
        ]
    );
}

#[hegel::test(test_cases = 300)]
fn a_step_says_every_part_once_wherever_it_leads(tc: hegel::TestCase) {
    const PARTS: [&str; 14] = [
        "tool", "title", "label", "name", "verb", "subject", "text", "receipt",
        "detail", "sub", "summary", "pill", "links", "age",
    ];
    let mut piece = json!({"piece": "step"});
    let mut want = Vec::new();
    for part in PARTS {
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => {}
            1 => piece[part] = json!(""),
            _ => {
                piece[part] = json!(format!("the {part}"));
                want.push(format!("the {part}"));
            }
        }
    }
    let leads = tc.draw(gs::integers::<u8>().max_value(2));
    match leads {
        0 => {}
        1 => piece["to"] = json!({"page": "notes", "params": {}}),
        _ => piece["action"] = json!("open"),
    }
    if leads > 0
        && !want
            .iter()
            .any(|w| ["the title", "the label", "the name"].contains(&&**w))
    {
        want.push("Open".into());
    }
    let opts = PieceSource {
        plugin: "demo",
        action_prefix: "luau/",
        map_link: None,
        app_credentials: false,
        submit_action: None,
    };
    let node = Node::lower(&piece, Some(&opts));
    let mut said = Vec::new();
    words(assert_valid_plan(&node), &mut said);
    said.sort();
    want.sort();
    assert_eq!(said, want);
    let (_, bindings) = node.plan_parts().unwrap();
    assert_eq!(bindings.len(), usize::from(leads > 0));
}
