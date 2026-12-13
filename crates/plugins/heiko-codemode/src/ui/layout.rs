//! Legacy `CARD` and `INSPECTOR` layout for `heiko-codemode`.

use heiko_agent::tool::RunId;
use heiko_ui_data::theme;
use heiko_ui_plugin::{
    CallData,
    ViewCx,
    points::{AtCard, AtRun},
    step::{Body, Step},
    tree::{ButtonSize, KeyValue, Kind, Node, Tone, open_key},
};
use serde_json::{Value, json};

use super::{
    CodemodeUi,
    inbox::{code, exact_request},
    model::{
        ACT,
        Action,
        Calls,
        OPEN,
        State,
        calls,
        calls_key,
        code_key,
        compact_json_preview,
        decisions,
        failure,
        inference_traces,
        inner,
        printed_key,
        receipt,
        requests_of,
        script,
        subject,
        trace_sections,
        wall,
    },
};
use crate::{
    description::NAME,
    format::formatted,
    modules,
    printed::printed,
    promotion,
    result::preview,
    store::Writes,
};

/// A small ghost button at the card's foot that opens what `key` names,
/// or closes it.
fn foot_button(key: &str, open: bool, show: &str, hide: &str) -> Node {
    Node::ghost_button(
        if open { hide } else { show },
        ButtonSize::Small,
        OPEN,
        json!({ "key": open_key(key), "open": !open }),
    )
}

/// A button that asks the host half for `action`.
fn button(label: &str, action: &Action) -> Node {
    Node::button(
        label,
        Kind::Plain,
        ButtonSize::Small,
        ACT,
        serde_json::to_value(action).unwrap_or(Value::Null),
    )
}

fn icon(name: &str, tone: Tone) -> Node {
    Node::Icon {
        name: name.into(),
        tone,
    }
}

/// A line marked by an icon in its tone: an error, a verdict.
fn marked(name: &str, tone: Tone, text: impl Into<String>) -> Node {
    Node::row([icon(name, tone), Node::mono(text)])
}

/// The `codemode` step: one row, which opens to its calls.
pub fn card(at: &AtCard, view: &mut ViewCx<'_, CodemodeUi>) -> Option<Step> {
    if at.tool != NAME {
        return None;
    }
    let data = &at.data;
    let open = |key: String| {
        view.ui_value(&open_key(&key))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    let opened = Opened {
        calls: open(calls_key(&at.call_id)),
        code: open(code_key(&at.call_id)),
        printed: open(printed_key(&at.call_id)),
    };
    Some(step(&at.call_id, data, opened))
}

/// What of a `codemode` call the person opened, as the plugin's UI
/// state keeps it: its calls, its script and what it printed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Opened {
    pub calls: bool,
    pub code: bool,
    pub printed: bool,
}

/// [`card`] for the call `call_id` with `data`, as far as it is
/// `opened`.
pub fn step(call_id: &str, data: &CallData, opened: Opened) -> Step {
    let calls = calls(call_id, data);
    let details = data.result.as_ref().and_then(|r| r.details.as_ref());
    let failed = data
        .result
        .as_ref()
        .and_then(|result| failure(&result.text, result.error));
    let (receipt, line_failed) = receipt(&calls, failed.as_deref());
    Step {
        subject: Some(subject(&calls, data.result.is_some())),
        receipt,
        failed: line_failed,
        body: Some(body(
            call_id,
            script(data),
            &calls,
            failed.as_deref(),
            details,
            opened,
        )),
        kind: Some(theme::ToolKind::Run),
        ..Step::default()
    }
}

/// The card under the row, there while it is `opened`: the calls, each
/// as its tool draws it; under them the script and what it printed,
/// when opened too, why it `failed` and what it stored; at the foot its
/// wall time and the buttons that show the script and what it printed.
pub fn body(
    call_id: &str,
    code: &str,
    calls: &Calls,
    failed: Option<&str>,
    details: Option<&Value>,
    opened: Opened,
) -> Body {
    let Opened {
        calls: open,
        code: code_open,
        printed: printed_open,
    } = opened;
    let returned: Vec<&str> = calls
        .rows
        .iter()
        .filter_map(|row| row.value.as_deref())
        .collect();
    let printed = details
        .map(|details| printed(details, &returned))
        .unwrap_or_default();
    let mut after = Vec::new();
    if !calls.complete {
        after.push(Body::output(vec![
            "More calls were made than the result lists.".into(),
        ]));
    }
    if code_open {
        after.push(Body::Code {
            lang: Some("luau".into()),
            text: formatted(code).to_string(),
            first_line: Some(1),
        });
    }
    if printed_open && !printed.is_empty() {
        after.push(Body::Output {
            lines: printed.lines.clone(),
            bad: Some(Vec::new()),
            quiet: printed.quiet.clone(),
            foot: Vec::new(),
            copy: false,
        });
    }
    if let Some(error) = failed {
        let lines: Vec<String> = error.lines().map(str::to_owned).collect();
        after.push(Body::Output {
            bad: Some((0..lines.len()).collect()),
            lines,
            quiet: Vec::new(),
            foot: Vec::new(),
            copy: false,
        });
    }
    let writes = details
        .and_then(|details| details.get("store"))
        .and_then(|store| serde_json::from_value::<Writes>(store.clone()).ok())
        .filter(|writes| !writes.is_empty());
    if let Some(writes) = writes {
        let mut parts = Vec::new();
        if !writes.set.is_empty() {
            let keys: Vec<&str> =
                writes.set.keys().map(String::as_str).collect();
            parts.push(format!("stored {}", keys.join(", ")));
        }
        if !writes.delete.is_empty() {
            parts.push(format!("deleted {}", writes.delete.join(", ")));
        }
        after.push(Body::output(vec![parts.join(" · ")]));
    }
    let foot = details
        .and_then(|details| details["wall_ms"].as_u64())
        .map(wall)
        .into_iter()
        .collect();
    let mut actions = Vec::new();
    if !printed.is_empty() {
        actions.push(foot_button(
            &printed_key(call_id),
            printed_open,
            "Show what it printed",
            "Hide what it printed",
        ));
    }
    if !code.is_empty() {
        actions.push(foot_button(
            &code_key(call_id),
            code_open,
            "Show the script",
            "Hide the script",
        ));
    }
    Body::Calls {
        calls: calls.rows.iter().map(inner).collect(),
        open,
        key: open_key(&calls_key(call_id)),
        after,
        foot,
        actions,
    }
}

/// The inspector: the store a run's scripts kept, its repository's
/// modules, its own, and its promotion requests.
pub fn inspector(_: &AtRun, view: &mut ViewCx<'_, CodemodeUi>) -> Option<Node> {
    let state = view.state?;
    let run = view.run.map(|run| &run.id);
    Some(inspector_tree(state, run))
}

/// The inspector's tree for `state`, in `run` when there is one.
pub fn inspector_tree(state: &State, run: Option<&RunId>) -> Node {
    let mut sections = vec![store_section(state, run)];
    if let Some((run, pin)) = run
        .and_then(|run| Some((run, state.repository_pins.get(run.0.as_ref())?)))
    {
        sections.push(repository_section(pin, run));
    }
    sections.push(modules_section(&state.modules, run));
    if let Some(run) = run {
        sections.push(promotions_section(&state.promotions, run));
    }
    Node::stack(sections)
}

/// The store a run's scripts kept, key by key, and its scripts' private
/// inference traces, each a section that opens to what it holds.
fn store_section(state: &State, run: Option<&RunId>) -> Node {
    let run = run.map_or(String::new(), ToString::to_string);
    let mut section = vec![Node::heading(format!(
        "Codemode store · {}",
        state.store.len()
    ))];
    section.push(if state.store.is_empty() {
        Node::text("Its scripts deleted everything they stored.")
    } else {
        Node::Rows {
            rows: state
                .store
                .iter()
                .map(|(key, value)| KeyValue {
                    key: key.clone(),
                    value: preview(&value.to_string(), 200),
                })
                .collect(),
        }
    });
    let inference = inference_traces(state);
    if !inference.is_empty() {
        section.push(Node::heading("Inference traces"));
        section.extend(inference.into_iter().map(|(id, trace)| {
            Node::Section {
                small: false,
                lead: Vec::new(),
                id: format!("codemode-trace-{run}-{id}"),
                title: format!("{id} · {}", trace.status()),
                open: false,
                children: trace_sections(&trace, true)
                    .into_iter()
                    .flat_map(|(name, value)| {
                        [
                            Node::heading(name),
                            Node::Code {
                                lang: None,
                                text: value,
                                first_line: None,
                            },
                        ]
                    })
                    .collect(),
            }
        }));
    }
    Node::stack(section)
}

/// The selected version first, followed by each previous immutable version.
fn modules_section(library: &modules::Library, run: Option<&RunId>) -> Node {
    let mut section = vec![Node::heading(format!(
        "Codemode modules · {}",
        library.selected().len()
    ))];
    if library.selected().is_empty() {
        section.push(Node::text("No modules defined in this run."));
        return Node::stack(section);
    }
    let Some(run) = run else {
        return Node::stack(section);
    };
    for (name, selected) in library.selected() {
        section.push(Node::heading(name.clone()));
        if let Some(definition) = library.versions().get(selected) {
            section.push(version_row(
                definition,
                true,
                library.tests(selected),
                Scope::Run(run),
            ));
        }
        let previous: Vec<_> = library
            .versions()
            .values()
            .filter(|definition| {
                definition.name() == name && definition.version() != selected
            })
            .collect();
        if !previous.is_empty() {
            section.push(Node::text("Previous versions"));
            for definition in previous {
                section.push(version_row(
                    definition,
                    false,
                    library.tests(definition.version()),
                    Scope::Run(run),
                ));
            }
        }
    }
    Node::stack(section)
}

/// Draw only definitions captured in this run's persisted repository pin.
fn repository_section(pin: &modules::RepositoryPin, run: &RunId) -> Node {
    let mut section = vec![Node::heading(format!(
        "Repository modules · {} selected",
        pin.selected.len()
    ))];
    for (name, version) in &pin.selected {
        if let Some(definition) = pin.resolve(name, Some(version)) {
            section.push(Node::heading(name.clone()));
            section.push(version_row(definition, true, &[], Scope::Pin(run)));
        }
    }
    for definition in pin.versions.values() {
        if pin
            .selected
            .get(definition.name())
            .is_some_and(|version| version == definition.version())
        {
            continue;
        }
        section.push(Node::heading(definition.name().to_owned()));
        section.push(version_row(definition, false, &[], Scope::Pin(run)));
    }
    Node::stack(section)
}

fn promotions_section(records: &[promotion::Record], run: &RunId) -> Node {
    let requests = requests_of(records, run);
    let mut section = vec![Node::heading(format!(
        "Repository promotion requests · {}",
        requests.len()
    ))];
    for request in requests {
        let status = match decisions(records, request).as_slice() {
            [] => "Pending",
            [promotion::Decision::Approved] => "Approved",
            [promotion::Decision::Declined] => "Declined",
            _ => "Conflicting",
        };
        let mut card = vec![
            Node::mono(format!(
                "{status} · {}@{} · {}",
                request.root.name(),
                request.root.version(),
                request.id
            )),
            Node::Section {
                small: false,
                lead: Vec::new(),
                id: format!("codemode-promotion-{run}-{}", request.id),
                title: "Show exact request".into(),
                open: false,
                children: exact_request(request),
            },
        ];
        if status == "Pending" {
            card.push(Node::row(
                [
                    ("Approve", promotion::Decision::Approved),
                    ("Decline", promotion::Decision::Declined),
                ]
                .map(|(label, decision)| {
                    button(
                        label,
                        &Action::Promote {
                            run: run.clone(),
                            request_id: request.id.clone(),
                            decision,
                        },
                    )
                }),
            ));
        }
        section.push(Node::Card {
            children: vec![Node::stack(card)],
        });
    }
    Node::stack(section)
}

/// Where a module version is listed: among the run's own, which it can
/// select and which have tests, or in its repository's pin.
#[derive(Clone, Copy)]
enum Scope<'a> {
    Run(&'a RunId),
    Pin(&'a RunId),
}

/// One module version: what it is, its source, signatures and tests,
/// each a section that opens; a previous one of the run's own can be
/// selected.
fn version_row(
    definition: &modules::Definition,
    selected: bool,
    tests: &[modules::ModuleTest],
    scope: Scope<'_>,
) -> Node {
    let name = definition.name();
    let version = definition.version();
    let (run, own) = match scope {
        Scope::Run(run) => (run, true),
        Scope::Pin(run) => (run, false),
    };
    let id = |what: &str| {
        format!(
            "codemode-module-{}-{run}-{what}-{version}",
            if own { "run" } else { "pin" }
        )
    };
    let mut header = vec![Node::mono(format!(
        "{} · {}",
        if selected { "Selected" } else { "Version" },
        version
    ))];
    if !selected && own {
        header.push(Node::Spacer);
        header.push(button(
            "Select version",
            &Action::Select {
                run: run.clone(),
                name: name.to_owned(),
                version: version.to_owned(),
            },
        ));
    }
    // Compact definitions are bounded at 16 KiB; no pretty-print
    // amplification.
    let signatures = serde_json::to_string(definition.signatures())
        .expect("signatures are JSON");
    let mut row = vec![
        Node::row(header),
        Node::text(format!(
            "Signatures: {}",
            compact_json_preview(definition.signatures(), 1024)
        )),
        Node::text(format!(
            "Dependencies: {}",
            if definition.dependencies().is_empty() {
                "none".to_owned()
            } else {
                definition
                    .dependencies()
                    .iter()
                    .map(|(name, version)| format!("{name}@{version}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        )),
        Node::Section {
            small: false,
            lead: Vec::new(),
            id: id("source"),
            title: "Show source".into(),
            open: false,
            children: vec![code("luau", formatted(definition.source()))],
        },
        Node::Section {
            small: false,
            lead: Vec::new(),
            id: id("signatures"),
            title: "Show signatures".into(),
            open: false,
            children: vec![code("json", signatures)],
        },
    ];
    if own {
        row.push(Node::mono(format!("Controlled tests · {}", tests.len())));
        row.push(Node::text("Run with mocked tool outputs."));
        for (index, test) in tests.iter().enumerate() {
            row.push(test_section(
                test,
                index,
                version,
                id(&format!("test-{index}")),
            ));
        }
    }
    Node::Card {
        children: vec![Node::stack(row)],
    }
}

/// A module's test: whether it passed, and, open, its script, the fake
/// calls it was given, what it returned and called, and its error.
fn test_section(
    test: &modules::ModuleTest,
    index: usize,
    version: &str,
    id: String,
) -> Node {
    let report = test.result();
    let mut children = vec![
        code("luau", formatted(test.code())),
        Node::text(format!(
            "Fake calls: {}",
            compact_json_preview(&test.tools(), 2048)
        )),
        Node::text(format!(
            "Output{}: {}",
            if report.output_truncated {
                " (truncated)"
            } else {
                ""
            },
            preview(&report.output, 2048)
        )),
        Node::text(format!(
            "Calls: {}",
            compact_json_preview(&report.calls, 2048)
        )),
    ];
    if let Some(error) = &report.error {
        children.push(marked(
            "blocked",
            Tone::Bad,
            format!(
                "Error{}: {}",
                if report.error_truncated {
                    " (truncated)"
                } else {
                    ""
                },
                preview(error, 2048)
            ),
        ));
    }
    Node::Section {
        small: false,
        lead: Vec::new(),
        id,
        title: format!(
            "{} · test {} · {}",
            if report.passed { "Passed" } else { "Failed" },
            index + 1,
            version
        ),
        open: false,
        children,
    }
}
