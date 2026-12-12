//! Live Rune editor + Class A CRDT draft sync tests covering issues #54-#58.

use std::sync::Arc;

use heiko_agent::tool::RunId as AgentRunId;
use heiko_crdt::dot::ReplicaId;
use heiko_ui_plugin::{ProjectId, tree::Node};
use heiko_ui_rune::{
    plugins::plugin_input_key,
    screen_runner::RuneScreenRunner,
    state::{RuneShellState, ShellAction, ShellRoute},
};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    class_a::{COMPOSER_DRAFT_PLUGIN, ClassAState},
    route::Route,
    update::HostUpdate,
    view::{Item, RunView},
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::{ClipboardContent, Env, Key, KeyEvent, Mods, Runtime, col};

fn key_char(ch: char) -> KeyEvent {
    KeyEvent {
        key: Key::Text(ch.to_string()),
        mods: Mods::default(),
    }
}

fn type_str(runner: &mut RuneScreenRunner, s: &str) {
    for ch in s.chars() {
        runner.send_key(key_char(ch));
    }
}

fn key_backspace() -> KeyEvent {
    KeyEvent {
        key: Key::Backspace,
        mods: Mods::default(),
    }
}

fn make_catalog(projects: &[(&str, &str)]) -> Catalog {
    let mut catalog = Catalog::default();
    for (id, name) in projects {
        catalog.projects.push(Project::new(
            ProjectId::from(*id),
            (*name).to_owned(),
            std::iter::empty::<heiko_ui_plugin::RepoId>(),
        ));
    }
    catalog
}

fn make_waiting_run(id: &str, title: &str, prompt: &str) -> RunView {
    let mut run = RunView::new(
        AgentRunId(Arc::from(id)),
        title.to_owned(),
        "coder",
        "gpt-5.4",
    );
    run.items.push(Item::User(prompt.to_owned()));
    run.items.push(Item::Text("Needs your answer.".to_owned()));
    run
}

fn extract_class_a_deltas(events: &[WorkspaceEvent]) -> Vec<ClassAState> {
    events
        .iter()
        .filter_map(|ev| match ev {
            WorkspaceEvent::Ui {
                class_a: Some(stamp),
                ..
            } => stamp.delta.as_deref().cloned(),
            _ => None,
        })
        .collect()
}

fn new_workspace_state(width: f32, replica_byte: u8) -> RuneShellState {
    RuneShellState::from_workspace(
        HeadlessWorkspace::new(ReplicaId::from_bytes([replica_byte; 16])),
        width,
    )
}

fn make_workspace_runner(
    replica_byte: u8,
    viewport: (f32, f32),
    catalog: &Catalog,
    route: Route,
) -> RuneScreenRunner {
    let mut state = new_workspace_state(viewport.0, replica_byte);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog.clone())), 1);
    state.navigate_workspace(route);
    state.take_workspace_events();
    RuneScreenRunner::new(state, viewport)
}

// ── Issue #54: Live composer typing, deletion, paste, host update & convergence ──

#[test]
fn issue_54_live_composer_typing_delete_paste_and_unrelated_host_update() {
    let catalog = make_catalog(&[("alpha", "Alpha")]);
    let mut runner =
        make_workspace_runner(1, (1440.0, 900.0), &catalog, Route::NewRun);

    runner
        .click("composer-input")
        .expect("focus composer-input on New Run");
    type_str(&mut runner, "Draft beforeX");
    let type_events = runner.state_mut().take_workspace_events();
    assert!(
        type_events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Ui {
                event,
                class_a: Some(_),
            } if event.plugin == COMPOSER_DRAFT_PLUGIN
                && event.key == "draft.new.alpha"
                && event.value.as_ref().and_then(|v| v.as_str()) == Some("Draft beforeX")
        )),
        "typing in Rune composer must emit causal heiko-composer draft edit, got {type_events:?}"
    );

    // Deletion via Backspace emits a causal delta.
    runner.send_key(key_backspace());
    let del_events = runner.state_mut().take_workspace_events();
    assert!(
        del_events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Ui {
                event,
                class_a: Some(_),
            } if event.plugin == COMPOSER_DRAFT_PLUGIN
                && event.key == "draft.new.alpha"
                && event.value.as_ref().and_then(|v| v.as_str()) == Some("Draft before")
        )),
        "deleting in Rune composer must emit causal draft edit, got {del_events:?}"
    );

    // Plain text paste emits a causal delta.
    runner.paste_content(ClipboardContent::new(" a host update"));
    let paste_events = runner.state_mut().take_workspace_events();
    assert_eq!(runner.state().composer_text(), "Draft before a host update");
    assert!(
        paste_events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Ui {
                event,
                class_a: Some(_),
            } if event.plugin == COMPOSER_DRAFT_PLUGIN
                && event.key == "draft.new.alpha"
                && event.value.as_ref().and_then(|v| v.as_str())
                    == Some("Draft before a host update")
        )),
        "pasting in Rune composer must emit causal draft edit, got {paste_events:?}"
    );

    // Apply an unrelated run update while still on New Run: draft must survive.
    let unrelated = make_waiting_run("r-other", "Other run", "hello");
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(unrelated)), 50);
    runner.invalidate();
    runner.settle();

    assert_eq!(
        runner.state().composer_text(),
        "Draft before a host update",
        "unrelated host update must not erase unsent composer draft"
    );
}

#[test]
fn issue_54_desktop_and_phone_converge_without_echo_or_caret_jump() {
    let catalog = make_catalog(&[("alpha", "Alpha")]);
    let mut desktop =
        make_workspace_runner(10, (1440.0, 900.0), &catalog, Route::NewRun);
    let mut phone =
        make_workspace_runner(20, (390.0, 844.0), &catalog, Route::NewRun);

    // Desktop seeds "hello" via real Rune input.
    desktop.click("composer-input").expect("focus desktop");
    type_str(&mut desktop, "hello");
    let seed_deltas =
        extract_class_a_deltas(&desktop.state_mut().take_workspace_events());
    assert!(!seed_deltas.is_empty());

    for delta in seed_deltas {
        phone
            .state_mut()
            .apply_host_update(&HostUpdate::ClassADelta(Box::new(delta)), 100);
    }
    phone.invalidate();
    phone.settle();
    assert_eq!(phone.state().composer_text(), "hello");
    assert!(
        phone.state_mut().take_workspace_events().is_empty(),
        "applying a remote draft must never echo"
    );

    // Move desktop caret to middle ("he|llo", byte 2) and insert "X",
    // while phone concurrently appends " world".
    desktop.state_mut().composer.set_caret(2);
    desktop.send_key(key_char('X'));
    assert_eq!(desktop.state().composer_text(), "heXllo");
    assert_eq!(desktop.state().composer.focus, 3);
    let d_desktop =
        extract_class_a_deltas(&desktop.state_mut().take_workspace_events());

    phone.click("composer-input").expect("focus phone");
    phone.state_mut().composer.set_caret(5);
    type_str(&mut phone, " world");
    assert_eq!(phone.state().composer_text(), "hello world");
    let d_phone =
        extract_class_a_deltas(&phone.state_mut().take_workspace_events());

    // Exchange concurrent deltas.
    for delta in d_phone {
        desktop
            .state_mut()
            .apply_host_update(&HostUpdate::ClassADelta(Box::new(delta)), 200);
    }
    for delta in d_desktop {
        phone
            .state_mut()
            .apply_host_update(&HostUpdate::ClassADelta(Box::new(delta)), 205);
    }
    desktop.invalidate();
    desktop.settle();
    phone.invalidate();
    phone.settle();

    assert_eq!(desktop.state().composer_text(), "heXllo world");
    assert_eq!(phone.state().composer_text(), "heXllo world");
    assert_eq!(
        desktop.state().composer.focus,
        3,
        "remote append must not jump desktop caret to end"
    );
    assert!(
        desktop.state_mut().take_workspace_events().is_empty(),
        "remote merge on desktop must not echo"
    );
    assert!(
        phone.state_mut().take_workspace_events().is_empty(),
        "remote merge on phone must not echo"
    );
    let root_d = desktop
        .state()
        .with_workspace(|ws| ws.synced.crdt.root_hash());
    let root_p = phone
        .state()
        .with_workspace(|ws| ws.synced.crdt.root_hash());
    assert_eq!(root_d, root_p);
}

// ── Issue #55: Clear shared composer draft on submit, fork, and slash commands ──

#[test]
fn issue_55_submit_fork_and_slash_clear_shared_draft_across_peers() {
    let catalog = make_catalog(&[("alpha", "Alpha")]);
    let mut desktop =
        make_workspace_runner(11, (1440.0, 900.0), &catalog, Route::NewRun);
    let mut phone =
        make_workspace_runner(21, (390.0, 844.0), &catalog, Route::NewRun);

    // 1. Seed shared draft, then submit from desktop's live editor.
    desktop.click("composer-input").expect("focus desktop");
    type_str(&mut desktop, "Ship it");
    let seed_deltas =
        extract_class_a_deltas(&desktop.state_mut().take_workspace_events());
    let stale_seed = seed_deltas.last().cloned().expect("seed delta");
    for delta in seed_deltas {
        phone
            .state_mut()
            .apply_host_update(&HostUpdate::ClassADelta(Box::new(delta)), 100);
    }
    assert_eq!(phone.state().composer_text(), "Ship it");

    desktop.click("composer-submit").expect("click submit");
    let submit_events = desktop.state_mut().take_workspace_events();
    assert!(
        submit_events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Ui {
                event,
                class_a: Some(_),
            } if event.plugin == COMPOSER_DRAFT_PLUGIN
                && event.key == "draft.new.alpha"
                && event.value.is_none()
        )),
        "submit must emit causal clear for draft.new.alpha, got {submit_events:?}"
    );
    assert!(
        submit_events
            .iter()
            .any(|ev| matches!(ev, WorkspaceEvent::NewRun { prompt, .. } if prompt == "Ship it")),
        "submit must emit NewRun"
    );
    assert_eq!(desktop.state().composer_text(), "");

    for delta in extract_class_a_deltas(&submit_events) {
        phone
            .state_mut()
            .apply_host_update(&HostUpdate::ClassADelta(Box::new(delta)), 200);
    }
    phone.invalidate();
    phone.settle();
    assert_eq!(phone.state().composer_text(), "");

    // Replaying the stale seed delta or receiving a failed-send Alert must NOT
    // resurrect the consumed text.
    desktop.state_mut().apply_host_update(
        &HostUpdate::ClassADelta(Box::new(stale_seed.clone())),
        210,
    );
    desktop.state_mut().apply_host_update(
        &HostUpdate::Alert {
            title: "Send failed".into(),
            message: "offline".into(),
        },
        220,
    );
    desktop.invalidate();
    desktop.settle();
    assert_eq!(
        desktop.state().composer_text(),
        "",
        "reconnect replay or failed-send alert must not resurrect consumed draft"
    );

    // A genuinely newer edit after clear starts a fresh draft epoch and wins.
    phone.click("composer-input").expect("focus phone");
    type_str(&mut phone, "Fresh draft");
    let newer_deltas =
        extract_class_a_deltas(&phone.state_mut().take_workspace_events());
    for delta in newer_deltas {
        desktop
            .state_mut()
            .apply_host_update(&HostUpdate::ClassADelta(Box::new(delta)), 300);
    }
    assert_eq!(desktop.state().composer_text(), "Fresh draft");

    // 2. ForkActiveRun on Route::NewRun (no target run) is a no-op and must
    // preserve the unsent draft.
    desktop.state_mut().apply(ShellAction::ForkActiveRun);
    assert_eq!(desktop.state().composer_text(), "Fresh draft");
    assert!(desktop.state_mut().take_workspace_events().is_empty());

    // 3. `/clear` slash command also emits a causal clear across peers.
    desktop.set_composer("/clear");
    let _ = desktop.state_mut().take_workspace_events();
    desktop.click("composer-submit").expect("submit /clear");
    let clear_events = desktop.state_mut().take_workspace_events();
    assert!(
        clear_events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Ui {
                event,
                class_a: Some(_),
            } if event.plugin == COMPOSER_DRAFT_PLUGIN
                && event.key == "draft.new.alpha"
                && event.value.is_none()
        )),
        "/clear must emit causal clear, got {clear_events:?}"
    );
    for delta in extract_class_a_deltas(&clear_events) {
        phone
            .state_mut()
            .apply_host_update(&HostUpdate::ClassADelta(Box::new(delta)), 400);
    }
    assert_eq!(phone.state().composer_text(), "");

    // 3. ForkActiveRun on Route::Run also clears the shared run draft.
    let run = make_waiting_run("r-fork", "Fork target", "hi");
    desktop
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(run.clone())), 450);
    phone
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(run)), 450);
    desktop
        .state_mut()
        .navigate_workspace(Route::Run(AgentRunId("r-fork".into())));
    phone
        .state_mut()
        .navigate_workspace(Route::Run(AgentRunId("r-fork".into())));
    desktop.invalidate();
    desktop.settle();
    phone.invalidate();
    phone.settle();
    desktop.state_mut().take_workspace_events();
    phone.state_mut().take_workspace_events();

    desktop.click("composer-input").expect("focus run composer");
    type_str(&mut desktop, "Fork branch prompt");
    for delta in
        extract_class_a_deltas(&desktop.state_mut().take_workspace_events())
    {
        phone
            .state_mut()
            .apply_host_update(&HostUpdate::ClassADelta(Box::new(delta)), 500);
    }
    assert_eq!(phone.state().composer_text(), "Fork branch prompt");

    desktop.state_mut().apply(ShellAction::ForkActiveRun);
    let fork_events = desktop.state_mut().take_workspace_events();
    assert!(
        fork_events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Ui {
                event,
                class_a: Some(_),
            } if event.plugin == COMPOSER_DRAFT_PLUGIN
                && event.key == "draft.run.r-fork"
                && event.value.is_none()
        )),
        "ForkActiveRun must emit causal clear for draft.run.r-fork, got {fork_events:?}"
    );
    assert!(
        fork_events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Fork { run, prompt, .. }
                if run.0.as_ref() == "r-fork" && prompt == "Fork branch prompt"
        )),
        "ForkActiveRun must emit WorkspaceEvent::Fork"
    );
    for delta in extract_class_a_deltas(&fork_events) {
        phone
            .state_mut()
            .apply_host_update(&HostUpdate::ClassADelta(Box::new(delta)), 550);
    }
    assert_eq!(desktop.state().composer_text(), "");
    assert_eq!(phone.state().composer_text(), "");
}

// ── Issue #56: Inbox preview replies and draft keys use the previewed run ──

#[test]
fn issue_56_inbox_preview_replies_and_draft_keys_use_previewed_run() {
    let catalog = make_catalog(&[("alpha", "Alpha")]);
    let mut runner =
        make_workspace_runner(30, (1440.0, 900.0), &catalog, Route::inbox());

    // Empty inbox: composer_draft_key is None, and SubmitPrompt never creates NewRun.
    assert_eq!(
        runner.state().with_workspace(|ws| ws.composer_draft_key()),
        None
    );
    runner.state_mut().composer.replace_text("stray");
    runner.state_mut().apply(ShellAction::SubmitPrompt);
    let empty_events = runner.state_mut().take_workspace_events();
    assert!(
        !empty_events
            .iter()
            .any(|ev| matches!(ev, WorkspaceEvent::NewRun { .. })),
        "empty Inbox must never emit NewRun, got {empty_events:?}"
    );
    runner.state_mut().composer.clear();

    // Add two waiting runs (Synced prepends newer runs, so apply r-ask-2 first
    // so r-ask-1 is the first waiting inbox item).
    let run1 = make_waiting_run("r-ask-1", "First ask", "q1");
    let run2 = make_waiting_run("r-ask-2", "Second ask", "q2");
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(run2)), 10);
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(run1)), 11);
    runner.invalidate();
    runner.settle();
    runner.state_mut().take_workspace_events();

    // Default preview resolves to first waiting run (r-ask-1).
    assert_eq!(
        runner.state().with_workspace(|ws| ws.composer_draft_key()),
        Some("draft.run.r-ask-1".to_owned())
    );
    runner
        .click("composer-input")
        .expect("focus inbox preview composer");
    type_str(&mut runner, "Reply to first");
    let draft_events = runner.state_mut().take_workspace_events();
    assert!(
        draft_events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Ui {
                event,
                class_a: Some(_),
            } if event.plugin == COMPOSER_DRAFT_PLUGIN
                && event.key == "draft.run.r-ask-1"
                && event.value.as_ref().and_then(|v| v.as_str()) == Some("Reply to first")
        )),
        "typing in Inbox preview must write draft.run.r-ask-1, got {draft_events:?}"
    );

    // Opening full Run(r-ask-1) shares the exact same draft.
    runner
        .state_mut()
        .navigate_workspace(Route::Run(AgentRunId("r-ask-1".into())));
    runner.invalidate();
    runner.settle();
    assert_eq!(runner.state().composer_text(), "Reply to first");

    // Switching Inbox preview to r-ask-2 must NOT carry r-ask-1's text.
    runner.state_mut().navigate_workspace(Route::Inbox {
        done: false,
        item: Some("inbox-r-ask-2".to_owned()),
    });
    runner.invalidate();
    runner.settle();
    runner.state_mut().take_workspace_events();
    assert_eq!(
        runner.state().with_workspace(|ws| ws.composer_draft_key()),
        Some("draft.run.r-ask-2".to_owned())
    );
    assert_eq!(
        runner.state().composer_text(),
        "",
        "switching Inbox preview must not carry previous run's draft"
    );

    // Type a reply to r-ask-2 and click Send -> must emit Say(r-ask-2), NEVER NewRun!
    runner
        .click("composer-input")
        .expect("focus inbox preview composer for r-ask-2");
    type_str(&mut runner, "Answer for second");
    runner.state_mut().take_workspace_events();
    runner.click("composer-submit").expect("send inbox reply");
    let send_events = runner.state_mut().take_workspace_events();
    assert!(
        send_events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Say { run, text, .. }
                if run.0.as_ref() == "r-ask-2" && text == "Answer for second"
        )),
        "Inbox preview Send must emit Say for previewed run r-ask-2, got {send_events:?}"
    );
    assert!(
        !send_events
            .iter()
            .any(|ev| matches!(ev, WorkspaceEvent::NewRun { .. })),
        "Inbox preview Send must never emit NewRun, got {send_events:?}"
    );
    assert!(
        send_events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Ui {
                event,
                class_a: Some(_),
            } if event.plugin == COMPOSER_DRAFT_PLUGIN
                && event.key == "draft.run.r-ask-2"
                && event.value.is_none()
        )),
        "Inbox preview Send must clear draft.run.r-ask-2"
    );
}

// ── Issue #57: Scope New Run drafts by project ──

#[test]
fn issue_57_new_run_drafts_are_scoped_by_project_and_isolate_legacy_key() {
    let catalog =
        make_catalog(&[("proj-a", "Project A"), ("proj-b", "Project B")]);
    let mut desktop =
        make_workspace_runner(40, (1440.0, 900.0), &catalog, Route::NewRun);
    let mut phone =
        make_workspace_runner(41, (390.0, 844.0), &catalog, Route::NewRun);

    // Seed a legacy unscoped `draft.new` in CRDT: project-scoped New Run must
    // NOT copy or display it.
    let mut legacy_delta = ClassAState::new();
    let legacy_stamp =
        heiko_crdt::dot::Hlc::new(50, 0, ReplicaId::from_bytes([99; 16]));
    let delta = legacy_delta.set_ui(
        COMPOSER_DRAFT_PLUGIN,
        "draft.new",
        Some(serde_json::Value::String("legacy text".into())),
        ReplicaId::from_bytes([99; 16]),
        legacy_stamp,
    );
    desktop
        .state_mut()
        .apply_host_update(&HostUpdate::ClassADelta(Box::new(delta)), 60);
    assert_eq!(
        desktop.state().with_workspace(|ws| ws.composer_draft_key()),
        Some("draft.new.proj-a".to_owned())
    );
    assert_eq!(
        desktop.state().composer_text(),
        "",
        "legacy draft.new must not leak into proj-a"
    );

    // Desktop and phone editing New Run in proj-a share `draft.new.proj-a`.
    desktop.click("composer-input").expect("focus proj-a");
    type_str(&mut desktop, "Alpha draft");
    let d_a =
        extract_class_a_deltas(&desktop.state_mut().take_workspace_events());
    for delta in d_a {
        phone
            .state_mut()
            .apply_host_update(&HostUpdate::ClassADelta(Box::new(delta)), 100);
    }
    assert_eq!(phone.state().composer_text(), "Alpha draft");

    // Switch desktop to proj-b and open New Run -> separate slot `draft.new.proj-b`.
    desktop
        .state_mut()
        .select_workspace_project(&ProjectId::from("proj-b"));
    desktop.state_mut().navigate_workspace(Route::NewRun);
    desktop.invalidate();
    desktop.settle();
    desktop.state_mut().take_workspace_events();

    assert_eq!(
        desktop.state().with_workspace(|ws| ws.composer_draft_key()),
        Some("draft.new.proj-b".to_owned())
    );
    assert_eq!(desktop.state().composer_text(), "");

    desktop.click("composer-input").expect("focus proj-b");
    type_str(&mut desktop, "Beta draft");
    let _ = desktop.state_mut().take_workspace_events();

    // Switching back to proj-a restores Alpha draft.
    desktop
        .state_mut()
        .select_workspace_project(&ProjectId::from("proj-a"));
    desktop.state_mut().navigate_workspace(Route::NewRun);
    desktop.invalidate();
    desktop.settle();
    assert_eq!(desktop.state().composer_text(), "Alpha draft");

    // Submitting in proj-a clears `draft.new.proj-a` without affecting `draft.new.proj-b`.
    desktop.click("composer-submit").expect("submit proj-a");
    let _ = desktop.state_mut().take_workspace_events();
    assert_eq!(desktop.state().composer_text(), "");

    desktop
        .state_mut()
        .select_workspace_project(&ProjectId::from("proj-b"));
    desktop.state_mut().navigate_workspace(Route::NewRun);
    desktop.invalidate();
    desktop.settle();
    assert_eq!(
        desktop.state().composer_text(),
        "Beta draft",
        "clearing proj-a draft must not affect proj-b draft"
    );
}

// ── Issue #58: Non-secret plugin input drafts sync; secret stays local ──

fn plugin_test_view(
    s: &RuneShellState,
    _cx: &mut rune::Cx<RuneShellState>,
) -> rune::El {
    let node = Node::Stack {
        children: vec![
            Node::Input {
                id: "rule".into(),
                placeholder: Some("Add rule".into()),
                multiline: false,
                submit: Some("add_rule".into()),
                keep: false,
                secret: false,
                local: false,
                focus: None,
            },
            Node::Input {
                id: "api_key".into(),
                placeholder: Some("Secret key".into()),
                multiline: false,
                submit: Some("save_key".into()),
                keep: false,
                secret: true,
                local: false,
                focus: None,
            },
        ],
    };
    col()
        .w_full()
        .h_full()
        .child(heiko_ui_rune::plugins::plugin_tree(
            s,
            "heiko-constitution",
            "constitution-page",
            &node,
            heiko_ui_state::plugins::Origin::default(),
            600.0,
        ))
}

fn settle_rt(rt: &mut Runtime<RuneShellState>) {
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);
}

const EDITOR_OWNER: &str = "shared-editor";
const SECRET_OWNER: &str = "secret-editor";
const EDITOR_DRAFT: &str = "entry.draft";
const EDITOR_KEY: &str = "plugin-input-shared-editor-entry.draft";
const SECRET_EDITOR_KEY: &str = "plugin-input-secret-editor-entry.draft";

fn live_field_view(
    state: &RuneShellState,
    _: &mut rune::Cx<RuneShellState>,
) -> rune::El {
    let mut body = col().w_full().h_full();
    if state.route == ShellRoute::History {
        return body;
    }
    let width = state.window_size.0;
    for (owner, secret) in [(EDITOR_OWNER, false), (SECRET_OWNER, true)] {
        let node = Node::Input {
            id: "entry".into(),
            placeholder: Some("Entry".into()),
            multiline: false,
            submit: Some("save_entry".into()),
            keep: false,
            secret,
            local: false,
            focus: None,
        };
        body = body.child(heiko_ui_rune::plugins::plugin_tree(
            state,
            owner,
            owner,
            &node,
            heiko_ui_state::plugins::Origin::default(),
            width,
        ));
    }
    body
}

fn field_snapshot(
    runtime: &Runtime<RuneShellState>,
    key: &str,
) -> rune::ElementInfo {
    runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing editor {key}"))
}

fn editor_resize(runtime: &mut Runtime<RuneShellState>, width: f32) {
    runtime.state.window_size.0 = width;
    runtime.set_viewport((width, 600.0), 1.0);
    runtime.invalidate();
    settle_rt(runtime);
}

fn assert_secret_absent(value: &impl serde::Serialize, secret: &str) {
    let bytes = heiko_crdt::canonical::encode_wire(value).unwrap();
    assert!(
        !bytes
            .windows(secret.len())
            .any(|bytes| bytes == secret.as_bytes())
    );
}

#[hegel::test(test_cases = 36)]
fn live_native_field_scopes_focus_edits_and_ime_across_resize_and_remount(
    tc: hegel::TestCase,
) {
    use hegel::generators as gs;

    let width = tc.draw(gs::sampled_from(vec![390.0, 690.0, 1040.0]));
    let suffix = tc.draw(gs::sampled_from(vec!["日本", "é!", "👩‍💻終"]));
    let private =
        tc.draw(gs::sampled_from(vec!["private-alpha-9", "private-beta-2"]));
    let resize_before_commit = tc.draw(gs::booleans());
    let secret_first = tc.draw(gs::booleans());
    let submit = tc.draw(gs::booleans());
    let mut state = new_workspace_state(800.0, 88);
    state.window_size = (800.0, 600.0);
    state.take_workspace_events();
    let mut rt = Runtime::new(
        state,
        live_field_view,
        (800.0, 600.0),
        Env::new(true, 1.0),
    );
    heiko_ui_kit_rune::assets::register_fonts(&mut rt);
    settle_rt(&mut rt);

    for secret in [secret_first, !secret_first] {
        if secret {
            rt.try_click(SECRET_EDITOR_KEY).unwrap();
            for character in private.chars() {
                rt.key(key_char(character));
                settle_rt(&mut rt);
            }
            let inspected = field_snapshot(&rt, SECRET_EDITOR_KEY);
            assert!(inspected.focused);
            assert!(inspected.text.is_none() && inspected.edit_range.is_none());
            assert!(inspected.text_size.is_none());
            assert!(rt.state.take_workspace_events().is_empty());
        } else {
            rt.try_click(EDITOR_KEY).unwrap();
            for ch in "seed".chars() {
                rt.key(key_char(ch));
                settle_rt(&mut rt);
            }
            rt.key(KeyEvent {
                key: Key::Command('a'),
                mods: Mods {
                    cmd: true,
                    ..Mods::default()
                },
            });
            settle_rt(&mut rt);
            let range = field_snapshot(&rt, EDITOR_KEY).edit_range.unwrap();
            assert_eq!(
                (range[0].min(range[1]), range[0].max(range[1])),
                (0, 4)
            );
            rt.ime(rune::Ime::Preedit("未".into(), Some((3, 3)), Vec::new()));
            settle_rt(&mut rt);
            if resize_before_commit {
                editor_resize(&mut rt, width);
            }
            let edit = &rt.state.plugin_inputs
                [&plugin_input_key(EDITOR_OWNER, EDITOR_DRAFT, false)];
            assert!(edit.is_composing());
            assert_eq!(edit.text, "seed");
            rt.ime(rune::Ime::Commit(suffix.to_owned()));
            settle_rt(&mut rt);
            if !resize_before_commit {
                editor_resize(&mut rt, width);
            }
            let element = field_snapshot(&rt, EDITOR_KEY);
            assert!(element.focused);
            assert_eq!(element.text.as_deref(), Some(suffix));
            assert!(
                element.rect[2] > 0.0
                    && element.rect[0] + element.rect[2] <= width
            );
            let events = rt.state.take_workspace_events();
            assert!(events.iter().any(|event| matches!(
                event,
                WorkspaceEvent::Ui { event, class_a: Some(_) } if event.plugin == EDITOR_OWNER
                    && event.key == EDITOR_DRAFT
                    && event.value.as_ref().and_then(serde_json::Value::as_str) == Some(suffix)
            )));
            assert_secret_absent(&events, private);
        }
    }

    assert_eq!(
        rt.state.plugin_inputs
            [&plugin_input_key(SECRET_OWNER, EDITOR_DRAFT, true)]
            .text,
        private
    );
    rt.state.with_workspace(|ws| {
        assert_eq!(
            ws.synced.crdt.draft_value(EDITOR_OWNER, EDITOR_DRAFT),
            Some(Some(suffix))
        );
        assert_eq!(
            ws.synced.crdt.draft_value(SECRET_OWNER, EDITOR_DRAFT),
            None
        );
        assert_secret_absent(&ws.synced.crdt, private);
    });

    rt.state.navigate_workspace(Route::History);
    rt.invalidate();
    settle_rt(&mut rt);
    assert!(
        !rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some(EDITOR_KEY))
    );
    rt.state.navigate_workspace(Route::inbox());
    rt.invalidate();
    settle_rt(&mut rt);
    assert_eq!(
        field_snapshot(&rt, EDITOR_KEY).text.as_deref(),
        Some(suffix)
    );
    rt.try_click(EDITOR_KEY).unwrap();
    if submit {
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
    } else {
        rt.key(KeyEvent {
            key: Key::Command('a'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        settle_rt(&mut rt);
        rt.key(key_backspace());
    }
    settle_rt(&mut rt);
    let events = rt.state.take_workspace_events();
    assert!(events.iter().any(|event| matches!(
        event,
        WorkspaceEvent::Ui { event, class_a: Some(_) }
            if event.plugin == EDITOR_OWNER && event.key == EDITOR_DRAFT && event.value.is_none()
    )));
    assert_secret_absent(&events, private);
    assert!(
        rt.state.plugin_inputs
            [&plugin_input_key(EDITOR_OWNER, EDITOR_DRAFT, false)]
            .text
            .is_empty()
    );
    assert_eq!(
        rt.state.plugin_inputs
            [&plugin_input_key(SECRET_OWNER, EDITOR_DRAFT, true)]
            .text,
        private
    );
}

#[test]
fn live_native_field_multiline_composer_submits_the_exact_ime_commit_after_resize()
 {
    let (mut desktop, mut phone) = two_composers();
    type_str(&mut desktop, "First line");
    desktop.send_key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    });
    desktop.ime(rune::Ime::Preedit("その".into(), Some((6, 6)), Vec::new()));
    desktop.resize(690.0, 900.0);
    assert!(desktop.state().composer.is_composing());
    desktop.ime(rune::Ime::Commit("日本語 🦀".into()));
    let expected = "First line\n日本語 🦀";
    assert_eq!(desktop.state().composer_text(), expected);
    send_deltas(&mut desktop, &mut phone, 15);
    assert_eq!(phone.state().composer_text(), expected);
    let field = desktop
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some("composer-input"))
        .expect("real composer");
    assert!(field.focused);
    assert!(field.rect[2] > 0.0 && field.rect[0] + field.rect[2] <= 690.0);
    desktop.send_key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    let events = desktop.state_mut().take_workspace_events();
    let prompts: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            WorkspaceEvent::NewRun { prompt, .. } => Some(prompt.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(prompts, [expected]);
    assert!(desktop.state().composer_text().is_empty());
}

#[test]
fn issue_58_non_secret_plugin_input_syncs_and_secret_stays_local() {
    let mut state_a = new_workspace_state(800.0, 50);
    state_a.take_workspace_events();
    let mut rt_a = Runtime::new(
        state_a,
        plugin_test_view,
        (800.0, 600.0),
        Env::new(true, 1.0),
    );
    heiko_ui_kit_rune::assets::register_fonts(&mut rt_a);
    settle_rt(&mut rt_a);

    let mut state_b = new_workspace_state(800.0, 51);
    state_b.take_workspace_events();
    let mut rt_b = Runtime::new(
        state_b,
        plugin_test_view,
        (800.0, 600.0),
        Env::new(true, 1.0),
    );
    heiko_ui_kit_rune::assets::register_fonts(&mut rt_b);
    settle_rt(&mut rt_b);

    // 1. Mount and type into the non-secret Constitution rule input on A.
    rt_a.try_click("plugin-input-heiko-constitution-rule.draft")
        .expect("focus non-secret input on A");
    for ch in "Keep diffs flat".chars() {
        rt_a.key(key_char(ch));
        settle_rt(&mut rt_a);
    }
    let a_events = rt_a.state.take_workspace_events();
    assert!(
        a_events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Ui {
                event,
                class_a: Some(_),
            } if event.plugin == "heiko-constitution"
                && event.key == "rule.draft"
                && event.value.as_ref().and_then(|v| v.as_str()) == Some("Keep diffs flat")
        )),
        "typing in non-secret plugin input must emit causal draft delta, got {a_events:?}"
    );

    // 2. Deliver seed to B, then edit locally on B so B has a cached local
    // TextEdit entry, then merge a remote edit from A into B's already-mounted field.
    for delta in extract_class_a_deltas(&a_events) {
        rt_b.state
            .apply_host_update(&HostUpdate::ClassADelta(Box::new(delta)), 100);
    }
    rt_b.invalidate();
    settle_rt(&mut rt_b);

    rt_b.try_click("plugin-input-heiko-constitution-rule.draft")
        .expect("focus non-secret input on B");
    rt_b.key(key_char('!'));
    settle_rt(&mut rt_b);
    let b_events = rt_b.state.take_workspace_events();
    assert_eq!(
        rt_b.state
            .plugin_inputs
            .get("heiko-constitution:rule.draft")
            .map(|e| e.text.as_str()),
        Some("Keep diffs flat!")
    );

    // Now A appends " always" while B is already mounted with its own cached TextEdit.
    for ch in " always".chars() {
        rt_a.key(key_char(ch));
        settle_rt(&mut rt_a);
    }
    let a_more = rt_a.state.take_workspace_events();
    for delta in extract_class_a_deltas(&a_more) {
        rt_b.state
            .apply_host_update(&HostUpdate::ClassADelta(Box::new(delta)), 200);
    }
    for delta in extract_class_a_deltas(&b_events) {
        rt_a.state
            .apply_host_update(&HostUpdate::ClassADelta(Box::new(delta)), 205);
    }
    rt_a.invalidate();
    settle_rt(&mut rt_a);
    rt_b.invalidate();
    settle_rt(&mut rt_b);

    let text_a = rt_a
        .state
        .plugin_inputs
        .get("heiko-constitution:rule.draft")
        .map(|e| e.text.clone());
    let text_b = rt_b
        .state
        .plugin_inputs
        .get("heiko-constitution:rule.draft")
        .map(|e| e.text.clone());
    assert_eq!(text_a, text_b, "mounted plugin inputs must converge");
    assert!(
        text_b
            .as_deref()
            .is_some_and(|t| t.contains("always") && t.contains('!')),
        "remote merge must reach already-mounted locally edited field, got {text_b:?}"
    );
    assert!(
        rt_b.state.take_workspace_events().is_empty(),
        "remote merge into mounted plugin input must not echo"
    );

    // 3. Secret input remains strictly local and emits NO draft payload.
    rt_a.try_click("plugin-input-heiko-constitution-api_key.draft")
        .expect("focus secret input on A");
    for ch in "sk-secret-123".chars() {
        rt_a.key(key_char(ch));
        settle_rt(&mut rt_a);
    }
    let secret_events = rt_a.state.take_workspace_events();
    assert!(
        secret_events.is_empty(),
        "secret plugin input must emit zero draft events, got {secret_events:?}"
    );
    // The secret buffer lives under its own namespace, so the plain key the
    // plugin's ui_state projection and remote drafts use stays empty.
    let secret_key =
        plugin_input_key("heiko-constitution", "api_key.draft", true);
    assert_eq!(
        rt_a.state
            .plugin_inputs
            .get(&secret_key)
            .map(|e| e.text.as_str()),
        Some("sk-secret-123")
    );
    assert!(
        !rt_a
            .state
            .plugin_inputs
            .contains_key("heiko-constitution:api_key.draft"),
        "secret plugin input must not sit under the projected draft key"
    );
    assert_eq!(
        rt_a.state.with_workspace(|ws| {
            ws.synced
                .crdt
                .draft_value("heiko-constitution", "api_key.draft")
                .flatten()
                .map(str::to_owned)
        }),
        None,
        "secret plugin input must never be stored in ClassAState::drafts"
    );

    // Even if a remote peer sends a ClassADelta for the secret key, the local
    // secret buffer must stay untouched.
    let mut forged = ClassAState::new();
    let forged_delta = forged.set_ui(
        "heiko-constitution",
        "api_key.draft",
        Some(serde_json::Value::String("forged-remote".into())),
        ReplicaId::from_bytes([99; 16]),
        heiko_crdt::dot::Hlc::new(999, 0, ReplicaId::from_bytes([99; 16])),
    );
    rt_a.state.apply_host_update(
        &HostUpdate::ClassADelta(Box::new(forged_delta)),
        1000,
    );
    assert_eq!(
        rt_a.state
            .plugin_inputs
            .get(&secret_key)
            .map(|e| e.text.as_str()),
        Some("sk-secret-123"),
        "remote delta must never overwrite a secret plugin input"
    );
}

// ── Hegel stateful property model: 2-peer live Rune + CRDT draft sync ──

struct LiveDraftSyncModel {
    desktop: RuneShellState,
    phone: RuneShellState,
    d_to_p: Vec<ClassAState>,
    p_to_d: Vec<ClassAState>,
    clock: u64,
}

impl LiveDraftSyncModel {
    fn new() -> Self {
        let catalog = make_catalog(&[("proj-a", "Alpha"), ("proj-b", "Beta")]);
        let run1 = make_waiting_run("r-1", "Ask One", "p1");
        let run2 = make_waiting_run("r-2", "Ask Two", "p2");

        let mut desktop = new_workspace_state(1440.0, 71);
        let mut phone = new_workspace_state(390.0, 72);
        for peer in [&mut desktop, &mut phone] {
            peer.apply_host_update(
                &HostUpdate::Catalog(Box::new(catalog.clone())),
                1,
            );
            peer.apply_host_update(&HostUpdate::Run(Box::new(run1.clone())), 2);
            peer.apply_host_update(&HostUpdate::Run(Box::new(run2.clone())), 3);
            peer.navigate_workspace(Route::NewRun);
            peer.take_workspace_events();
        }
        Self {
            desktop,
            phone,
            d_to_p: Vec::new(),
            p_to_d: Vec::new(),
            clock: 100,
        }
    }

    fn tick(&mut self) -> u64 {
        self.clock += 10;
        self.clock
    }

    fn peer_mut(&mut self, idx: u8) -> &mut RuneShellState {
        if idx == 0 {
            &mut self.desktop
        } else {
            &mut self.phone
        }
    }

    fn enqueue(&mut self, from: u8, events: &[WorkspaceEvent]) {
        let deltas = extract_class_a_deltas(events);
        if from == 0 {
            self.d_to_p.extend(deltas);
        } else {
            self.p_to_d.extend(deltas);
        }
    }
}

#[hegel::state_machine]
impl LiveDraftSyncModel {
    #[rule(weight = 5)]
    fn edit_composer(&mut self, tc: hegel::TestCase) {
        let peer = tc.draw(hegel::generators::integers::<u8>().max_value(1));
        let token = tc.draw(hegel::generators::sampled_from(vec![
            "a", "b", " hello", "", "fix",
        ]));
        let append = tc.draw(hegel::generators::booleans());
        let now = self.tick();

        let events = {
            let s = self.peer_mut(peer);
            if append && !token.is_empty() {
                let next = format!("{}{token}", s.composer.text);
                s.composer.amend_text(next);
            } else {
                s.composer.replace_text(token);
            }
            s.sync_composer_edit_to_workspace_at(now);
            s.take_workspace_events()
        };
        self.enqueue(peer, &events);
    }

    #[rule(weight = 3)]
    fn navigate_route(&mut self, tc: hegel::TestCase) {
        let peer = tc.draw(hegel::generators::integers::<u8>().max_value(1));
        let choice = tc.draw(hegel::generators::integers::<u8>().max_value(4));
        let route = match choice {
            0 => Route::NewRun,
            1 => Route::Run(AgentRunId("r-1".into())),
            2 => Route::Run(AgentRunId("r-2".into())),
            3 => Route::Inbox {
                done: false,
                item: Some("inbox-r-1".into()),
            },
            _ => Route::Inbox {
                done: false,
                item: Some("inbox-r-2".into()),
            },
        };
        let s = self.peer_mut(peer);
        s.navigate_workspace(route);
        let events = s.take_workspace_events();
        // Navigating must never emit a composer draft delta.
        assert!(
            extract_class_a_deltas(&events).is_empty(),
            "navigation must not echo draft deltas"
        );
    }

    #[rule(weight = 2)]
    fn switch_project(&mut self, tc: hegel::TestCase) {
        let peer = tc.draw(hegel::generators::integers::<u8>().max_value(1));
        let proj =
            tc.draw(hegel::generators::sampled_from(vec!["proj-a", "proj-b"]));
        let s = self.peer_mut(peer);
        s.select_workspace_project(&ProjectId::from(proj));
        s.navigate_workspace(Route::NewRun);
        let events = s.take_workspace_events();
        assert!(extract_class_a_deltas(&events).is_empty());
    }

    #[rule(weight = 3)]
    fn unrelated_host_update(&mut self, tc: hegel::TestCase) {
        let peer = tc.draw(hegel::generators::integers::<u8>().max_value(1));
        let now = self.tick();
        let s = self.peer_mut(peer);
        let before = s.composer_text().to_owned();
        s.apply_host_update(
            &HostUpdate::Alert {
                title: "Notice".into(),
                message: "unrelated".into(),
            },
            now,
        );
        assert_eq!(
            s.composer_text(),
            before,
            "unrelated host update must preserve composer text"
        );
        let events = s.take_workspace_events();
        assert!(extract_class_a_deltas(&events).is_empty());
    }

    #[rule(weight = 2)]
    fn submit_or_clear(&mut self, tc: hegel::TestCase) {
        let peer = tc.draw(hegel::generators::integers::<u8>().max_value(1));
        let action_kind =
            tc.draw(hegel::generators::integers::<u8>().max_value(2));
        let now = self.tick();
        let events = {
            let s = self.peer_mut(peer);
            let on_inbox = s
                .with_workspace(|ws| matches!(ws.route(), Route::Inbox { .. }));
            match action_kind {
                0 => {
                    s.apply(ShellAction::SubmitPrompt);
                    let evs = s.take_workspace_events();
                    if on_inbox {
                        assert!(
                            !evs.iter().any(|e| matches!(
                                e,
                                WorkspaceEvent::NewRun { .. }
                            )),
                            "Inbox submit must never emit NewRun"
                        );
                    }
                    evs
                }
                1 => {
                    s.apply(ShellAction::ForkActiveRun);
                    s.take_workspace_events()
                }
                _ => {
                    s.clear_composer_draft_in_workspace_at(now);
                    s.take_workspace_events()
                }
            }
        };
        self.enqueue(peer, &events);
    }

    #[rule(weight = 2)]
    fn edit_plugin_inputs(&mut self, tc: hegel::TestCase) {
        let peer = tc.draw(hegel::generators::integers::<u8>().max_value(1));
        let is_secret = tc.draw(hegel::generators::booleans());
        let val = tc.draw(hegel::generators::sampled_from(vec![
            "rule-1", "rule-2", "",
        ]));
        let now = self.tick();
        let events = {
            let s = self.peer_mut(peer);
            if is_secret {
                s.plugin_inputs
                    .entry("heiko-constitution:secret.draft".to_owned())
                    .or_insert_with(|| rune::TextEdit::new("").secure())
                    .replace_text(val);
                s.take_workspace_events()
            } else {
                let fk = "heiko-constitution:rule.draft".to_owned();
                s.plugin_inputs.entry(fk).or_default().replace_text(val);
                s.sync_plugin_input_to_workspace_at(
                    "heiko-constitution",
                    "rule.draft",
                    now,
                );
                s.take_workspace_events()
            }
        };
        if is_secret {
            assert!(
                events.is_empty(),
                "secret plugin input must never emit events"
            );
        } else {
            self.enqueue(peer, &events);
        }
    }

    #[rule(weight = 5)]
    fn deliver_delta(&mut self, tc: hegel::TestCase) {
        let from = tc.draw(hegel::generators::integers::<u8>().max_value(1));
        let queue = if from == 0 {
            &mut self.d_to_p
        } else {
            &mut self.p_to_d
        };
        tc.assume(!queue.is_empty());
        let idx = tc.draw(
            hegel::generators::integers::<usize>().max_value(queue.len() - 1),
        );
        let delta = queue.remove(idx);
        let now = self.tick();
        let target = if from == 0 {
            &mut self.phone
        } else {
            &mut self.desktop
        };
        target
            .apply_host_update(&HostUpdate::ClassADelta(Box::new(delta)), now);
        let echo = target.take_workspace_events();
        assert!(
            extract_class_a_deltas(&echo).is_empty(),
            "delivering a remote delta must never echo back, got {echo:?}"
        );
    }

    #[invariant(always_run)]
    fn invariants(&self, _tc: hegel::TestCase) {
        for peer in [&self.desktop, &self.phone] {
            // 1. Live Rune composer always matches workspace composer text.
            let ws_text =
                peer.with_workspace(|ws| ws.fields.composer.text().to_owned());
            assert_eq!(peer.composer_text(), ws_text);

            // 2. Secret plugin input never enters ClassAState::drafts.
            let secret_in_crdt = peer.with_workspace(|ws| {
                ws.synced
                    .crdt
                    .draft_value("heiko-constitution", "secret.draft")
                    .is_some()
            });
            assert!(!secret_in_crdt);

            // 3. NewRun draft key is always project-scoped (never legacy draft.new).
            if peer.route == ShellRoute::NewRun {
                let key = peer.with_workspace(|ws| ws.composer_draft_key());
                assert!(
                    matches!(
                        key.as_deref(),
                        Some("draft.new.proj-a" | "draft.new.proj-b")
                    ),
                    "project-scoped NewRun must never use legacy draft.new, got {key:?}"
                );
            }
        }

        // 4. When in-flight queues are empty, CRDT state and shared views converge.
        if self.d_to_p.is_empty() && self.p_to_d.is_empty() {
            let root_d =
                self.desktop.with_workspace(|ws| ws.synced.crdt.root_hash());
            let root_p =
                self.phone.with_workspace(|ws| ws.synced.crdt.root_hash());
            assert_eq!(root_d, root_p);

            let key_d =
                self.desktop.with_workspace(|ws| ws.composer_draft_key());
            let key_p = self.phone.with_workspace(|ws| ws.composer_draft_key());
            if key_d.is_some() && key_d == key_p {
                assert_eq!(
                    self.desktop.composer_text(),
                    self.phone.composer_text()
                );
            }
        }
    }
}

#[hegel::test(test_cases = 100)]
fn live_rune_draft_sync_state_machine_invariants(tc: hegel::TestCase) {
    hegel::stateful::machine(LiveDraftSyncModel::new())
        .steps(40)
        .run(tc);
}

// ── Issue #88: real editor gestures while remote draft edits arrive ──
//
// Each test drives the composer through Rune's own event path (keys,
// paste, IME, selection), sends the causal deltas it emits to a second
// replica, and applies the other replica's concurrent deltas while the
// local editor is mid-gesture. IME here is synthetic: `Ime` events reach
// the focused field as a platform input method's would, but no input
// method runs, so this is not a platform-native IME smoke test.

/// Two composers on one draft, desktop and phone, both on New Run.
fn two_composers() -> (RuneScreenRunner, RuneScreenRunner) {
    let catalog = make_catalog(&[("alpha", "Alpha")]);
    let mut desktop =
        make_workspace_runner(60, (1440.0, 900.0), &catalog, Route::NewRun);
    let mut phone =
        make_workspace_runner(61, (390.0, 844.0), &catalog, Route::NewRun);
    desktop
        .click("composer-input")
        .expect("focus desktop composer");
    phone.click("composer-input").expect("focus phone composer");
    (desktop, phone)
}

/// Sends every draft delta `from` emitted since the last call to `to`.
fn send_deltas(
    from: &mut RuneScreenRunner,
    to: &mut RuneScreenRunner,
    now: u64,
) {
    let deltas =
        extract_class_a_deltas(&from.state_mut().take_workspace_events());
    for delta in deltas {
        to.state_mut()
            .apply_host_update(&HostUpdate::ClassADelta(Box::new(delta)), now);
    }
    to.invalidate();
    to.settle();
    assert!(
        to.state_mut().take_workspace_events().is_empty(),
        "applying a remote draft must never echo"
    );
}

fn undo_key() -> KeyEvent {
    KeyEvent {
        key: Key::Command('z'),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    }
}

fn assert_converged(desktop: &RuneScreenRunner, phone: &RuneScreenRunner) {
    assert_eq!(
        desktop.state().composer_text(),
        phone.state().composer_text()
    );
    let root = |r: &RuneScreenRunner| {
        r.state().with_workspace(|ws| ws.synced.crdt.root_hash())
    };
    assert_eq!(root(desktop), root(phone));
}

/// Undo is a local editor gesture like any other: what it restores is a
/// draft edit that reaches the other replica.
#[test]
fn issue_88_undo_emits_a_draft_edit_the_other_replica_applies() {
    let (mut desktop, mut phone) = two_composers();
    type_str(&mut desktop, "hello");
    send_deltas(&mut desktop, &mut phone, 10);
    desktop.paste_content(ClipboardContent::new(" world"));
    send_deltas(&mut desktop, &mut phone, 11);
    assert_eq!(phone.state().composer_text(), "hello world");

    desktop.send_key(undo_key());
    assert_eq!(
        desktop.state().composer_text(),
        "hello",
        "undo takes back the paste"
    );
    send_deltas(&mut desktop, &mut phone, 12);
    assert_eq!(phone.state().composer_text(), "hello");
    assert_converged(&desktop, &phone);
}

/// Undo never deletes another replica's text. The editor's history holds
/// whole-text snapshots, so a remote edit ends the local undo history:
/// undo then covers only what was typed after it arrived. Before, the
/// remote edit was folded into the newest local step and undo removed it.
#[test]
fn issue_88_undo_after_a_remote_edit_keeps_the_remote_text() {
    let (mut desktop, mut phone) = two_composers();
    type_str(&mut desktop, "hello");
    send_deltas(&mut desktop, &mut phone, 10);
    desktop.paste_content(ClipboardContent::new(" world"));
    send_deltas(&mut desktop, &mut phone, 11);

    phone.state_mut().composer.set_caret(0);
    type_str(&mut phone, "> ");
    send_deltas(&mut phone, &mut desktop, 12);
    assert_eq!(desktop.state().composer_text(), "> hello world");

    desktop.send_key(undo_key());
    assert_eq!(
        desktop.state().composer_text(),
        "> hello world",
        "nothing typed here since the remote edit: undo has nothing to take"
    );

    desktop
        .state_mut()
        .composer
        .set_caret("> hello world".len());
    type_str(&mut desktop, "!");
    desktop.send_key(undo_key());
    assert_eq!(desktop.state().composer_text(), "> hello world");
    send_deltas(&mut desktop, &mut phone, 13);
    assert_eq!(phone.state().composer_text(), "> hello world");
    assert_converged(&desktop, &phone);
}

/// A remote edit arriving mid-composition leaves the composition alone:
/// the marked text is not part of the draft until committed, stays drawn
/// at the caret, and the commit lands where the user was composing.
#[test]
fn issue_88_remote_edit_during_ime_composition_keeps_the_composition() {
    let (mut desktop, mut phone) = two_composers();
    type_str(&mut desktop, "ab");
    send_deltas(&mut desktop, &mut phone, 10);

    desktop.ime(rune::Ime::Preedit("にほ".into(), Some((6, 6)), Vec::new()));
    assert!(desktop.state().composer.is_composing());
    assert_eq!(desktop.state().composer_text(), "ab");
    assert!(
        extract_class_a_deltas(&desktop.state_mut().take_workspace_events())
            .is_empty(),
        "marked text is not a draft edit"
    );

    // The phone edits before the caret while the desktop composes.
    phone.state_mut().composer.set_caret(0);
    type_str(&mut phone, "Z");
    send_deltas(&mut phone, &mut desktop, 11);
    assert_eq!(desktop.state().composer_text(), "Zab");
    assert!(
        desktop.state().composer.is_composing(),
        "composition survives"
    );
    assert_eq!(
        desktop.state().composer.preedit().map(|(text, _)| text),
        Some("にほ")
    );

    desktop.ime(rune::Ime::Commit("日本".into()));
    assert!(!desktop.state().composer.is_composing());
    assert_eq!(desktop.state().composer_text(), "Zab日本");
    send_deltas(&mut desktop, &mut phone, 12);
    assert_eq!(phone.state().composer_text(), "Zab日本");
    assert_converged(&desktop, &phone);
}

/// A selection keeps covering the same text when a remote edit lands
/// before it, and typing over it replaces exactly that text everywhere.
#[test]
fn issue_88_selection_follows_its_text_across_a_remote_insert() {
    let (mut desktop, mut phone) = two_composers();
    type_str(&mut desktop, "hello world");
    send_deltas(&mut desktop, &mut phone, 10);

    desktop.state_mut().composer.set_selection(6, 11);
    assert_eq!(desktop.state().composer.selected(), "world");

    phone.state_mut().composer.set_caret(0);
    type_str(&mut phone, "Oh ");
    send_deltas(&mut phone, &mut desktop, 11);
    assert_eq!(desktop.state().composer_text(), "Oh hello world");
    assert_eq!(
        desktop.state().composer.selected(),
        "world",
        "the selection moves with its text"
    );

    type_str(&mut desktop, "there");
    send_deltas(&mut desktop, &mut phone, 12);
    assert_eq!(desktop.state().composer_text(), "Oh hello there");
    assert_eq!(phone.state().composer_text(), "Oh hello there");
    assert_converged(&desktop, &phone);
}

/// #72 at the editor: one edit that changes two separate characters
/// (`[abc]` to `[AbC]`, as a whole-text rewrite) against the other
/// replica deleting the untouched middle with Backspace. The deletion
/// wins on both: the rewrite keeps `b`'s identity instead of re-inserting
/// it.
#[test]
fn issue_88_disjoint_rewrite_against_concurrent_backspace_keeps_the_delete() {
    let (mut desktop, mut phone) = two_composers();
    type_str(&mut desktop, "[abc]");
    send_deltas(&mut desktop, &mut phone, 10);

    desktop.set_composer("[AbC]");
    phone.state_mut().composer.set_caret(3);
    phone.send_key(key_backspace());
    assert_eq!(phone.state().composer_text(), "[ac]");

    let from_desktop =
        extract_class_a_deltas(&desktop.state_mut().take_workspace_events());
    let from_phone =
        extract_class_a_deltas(&phone.state_mut().take_workspace_events());
    for (to, deltas) in [(&mut phone, from_desktop), (&mut desktop, from_phone)]
    {
        for delta in deltas {
            to.state_mut().apply_host_update(
                &HostUpdate::ClassADelta(Box::new(delta)),
                11,
            );
        }
        to.invalidate();
        to.settle();
    }
    assert_eq!(desktop.state().composer_text(), "[AC]");
    assert_eq!(phone.state().composer_text(), "[AC]");
    assert_converged(&desktop, &phone);
}

#[test]
fn dismissing_the_slash_toolbar_leaves_the_peer_draft_untouched() {
    let (mut desktop, mut phone) = two_composers();
    desktop.set_composer("keep café");
    send_deltas(&mut desktop, &mut phone, 100);
    let before = desktop
        .state()
        .with_workspace(|ws| ws.synced.crdt.root_hash());

    desktop.click("composer-slash-btn").unwrap();
    desktop.send_key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    assert_eq!(desktop.state().composer_text(), "keep café");
    assert!(desktop.state_mut().take_workspace_events().is_empty());
    assert_eq!(
        desktop
            .state()
            .with_workspace(|ws| ws.synced.crdt.root_hash()),
        before
    );
    assert_converged(&desktop, &phone);
}

#[test]
fn slash_suggestions_clear_only_the_source_draft_on_both_replicas() {
    for command in ["clear", "models"] {
        let catalog = make_catalog(&[("alpha", "Alpha"), ("beta", "Beta")]);
        let mut desktop =
            make_workspace_runner(70, (1440.0, 900.0), &catalog, Route::NewRun);
        let mut phone =
            make_workspace_runner(71, (390.0, 844.0), &catalog, Route::NewRun);

        desktop
            .state_mut()
            .select_workspace_project(&ProjectId::from("beta"));
        desktop.state_mut().navigate_workspace(Route::NewRun);
        desktop.set_composer("other project");
        send_deltas(&mut desktop, &mut phone, 100);

        desktop
            .state_mut()
            .select_workspace_project(&ProjectId::from("alpha"));
        desktop.state_mut().navigate_workspace(Route::NewRun);
        desktop.set_composer("/");
        let seed = extract_class_a_deltas(
            &desktop.state_mut().take_workspace_events(),
        );
        for delta in &seed {
            phone.state_mut().apply_host_update(
                &HostUpdate::ClassADelta(Box::new(delta.clone())),
                101,
            );
        }
        assert_eq!(phone.state().composer_text(), "/");

        desktop.click(&format!("slash-{command}")).unwrap();
        let events = desktop.state_mut().take_workspace_events();
        assert_eq!(events.len(), 1, "one causal clear, got {events:?}");
        assert!(
            matches!(&events[0], WorkspaceEvent::Ui { event, class_a: Some(_) }
            if event.plugin == COMPOSER_DRAFT_PLUGIN
                && event.key == "draft.new.alpha"
                && event.value.is_none())
        );
        for delta in extract_class_a_deltas(&events).into_iter().chain(seed) {
            phone.state_mut().apply_host_update(
                &HostUpdate::ClassADelta(Box::new(delta)),
                102,
            );
        }
        desktop.state_mut().navigate_workspace(Route::NewRun);
        assert_eq!(desktop.state().composer_text(), "");
        assert_eq!(phone.state().composer_text(), "");
        assert_converged(&desktop, &phone);

        for runner in [&mut desktop, &mut phone] {
            runner
                .state_mut()
                .select_workspace_project(&ProjectId::from("beta"));
            runner.state_mut().navigate_workspace(Route::NewRun);
            assert_eq!(runner.state().composer_text(), "other project");
        }
    }
}
