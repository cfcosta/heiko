use std::{
    sync::{LazyLock, Mutex},
    time::Duration,
};

use heiko_agent::event::StopReason;
use heiko_ui_client::transcript_text::{Action, TextRowKind};
use heiko_ui_plugin::{
    Declaration,
    Manifest,
    UiPlugin,
    ViewCx,
    points::{self, AtAnchor, AtMessage, AtRun},
    tree::{ButtonSize, Kind, Node},
};
use heiko_ui_state::{
    route::Route,
    view::{Item, RunStatus as ViewRunStatus},
    workspace::WorkspaceEvent,
};
use serde_json::{Value, json};

use super::*;
use crate::state::DesktopAction;

const TRANSCRIPT_TEXT_ROOT: &str = r#"
local ui = require("heiko").ui
local run_header = require("run-header")
local transcript_text = require("transcript-text")
return ui.root { id = "window", render = function(window, nav, body, children)
    if window.run_chrome then
        local run_body = if window.transcript_text and window.run_chrome.available
            then transcript_text.render(window.transcript_text, nav, children)
            else body
        return run_header.render(window.run_chrome, window, nav, run_body, children)
    end
    return ui.stack({ body })
end }
"#;

const USER_MSG_PLUGIN: &str = "test-user-msg-plugin";
const ANCHOR_PLUGIN: &str = "test-anchor-plugin";
const CONTEXT_PLUGIN: &str = "test-context-plugin";

#[derive(Default)]
struct TextPluginFixtures {
    show_user_msg: bool,
    show_anchor: bool,
    anchor_version: u32,
    show_context: bool,
}

static TEXT_FIXTURES: LazyLock<Mutex<TextPluginFixtures>> =
    LazyLock::new(|| Mutex::new(TextPluginFixtures::default()));

struct TestUserMessagePlugin;

impl UiPlugin for TestUserMessagePlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        USER_MSG_PLUGIN
    }

    fn declaration(&self) -> Declaration {
        Declaration::default().fills(&[points::USER_MESSAGE.name])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(
            points::USER_MESSAGE,
            |at: &AtMessage, _view: &mut ViewCx<'_, Self>| {
                if !TEXT_FIXTURES.lock().unwrap().show_user_msg {
                    return None;
                }
                Some(Node::stack([
                    Node::text(format!("Custom user: {}", at.text)),
                    Node::button(
                        "User Plugin Act",
                        Kind::Plain,
                        ButtonSize::Small,
                        "user_msg_act",
                        json!({ "index": at.index }),
                    ),
                ]))
            },
        )
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        view.handle.act(json!({
            "owner": USER_MSG_PLUGIN,
            "action": action,
            "args": args,
        }));
    }
}

struct TestAnchorPlugin;

impl UiPlugin for TestAnchorPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        ANCHOR_PLUGIN
    }

    fn declaration(&self) -> Declaration {
        Declaration::default().fills(&[points::TRANSCRIPT.name])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(
            points::TRANSCRIPT,
            |at: &AtAnchor, _view: &mut ViewCx<'_, Self>| {
                let cfg = TEXT_FIXTURES.lock().unwrap();
                if !cfg.show_anchor {
                    return None;
                }
                let ver = cfg.anchor_version;
                Some(Node::stack([
                    Node::text(format!("Anchor {} v{ver}", at.key)),
                    Node::button(
                        format!("Anchor Action v{ver}"),
                        Kind::Primary,
                        ButtonSize::Small,
                        "anchor_act",
                        json!({ "key": at.key, "version": ver }),
                    ),
                ]))
            },
        )
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        view.handle.act(json!({
            "owner": ANCHOR_PLUGIN,
            "action": action,
            "args": args,
        }));
    }
}

struct TestContextPlugin;

impl UiPlugin for TestContextPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        CONTEXT_PLUGIN
    }

    fn declaration(&self) -> Declaration {
        Declaration::default().fills(&[points::CONTEXT.name])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(
            points::CONTEXT,
            |at: &AtRun, _view: &mut ViewCx<'_, Self>| {
                if !TEXT_FIXTURES.lock().unwrap().show_context {
                    return None;
                }
                Some(Node::stack([
                    Node::text(format!("Context meter for {}", at.run.id.0)),
                    Node::button(
                        "Context Action",
                        Kind::Plain,
                        ButtonSize::Small,
                        "context_act",
                        json!({ "run": at.run.id.0.as_ref() }),
                    ),
                ]))
            },
        )
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        view.handle.act(json!({
            "owner": CONTEXT_PLUGIN,
            "action": action,
            "args": args,
        }));
    }
}

fn install_text_plugins(
    show_user_msg: bool,
    show_anchor: bool,
    anchor_version: u32,
    show_context: bool,
) {
    heiko_ui_state::plugins::install_if_unset(|| {
        heiko_ui_plugin::Registry::new()
            .with(TestUserMessagePlugin)
            .with(TestAnchorPlugin)
            .with(TestContextPlugin)
    });
    *TEXT_FIXTURES.lock().unwrap() = TextPluginFixtures {
        show_user_msg,
        show_anchor,
        anchor_version,
        show_context,
    };
}

fn install_transcript_text_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), TRANSCRIPT_TEXT_ROOT.into()),
                (
                    "run-header".into(),
                    include_str!(
                        "../../../../../../client/default/src/run-header.luau"
                    )
                    .into(),
                ),
                (
                    "run-fork".into(),
                    include_str!(
                        "../../../../../../client/default/src/run-fork.luau"
                    )
                    .into(),
                ),
                (
                    "direnv-contributions".into(),
                    include_str!(
                        "../../../../../../client/default/src/direnv-contributions.luau"
                    )
                    .into(),
                ),
                (
                    "transcript-text".into(),
                    include_str!(
                        "../../../../../../client/default/src/transcript-text.luau"
                    )
                    .into(),
                ),
            ]
            .into(),
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
}

fn current(runner: &RuneScreenRunner) -> Arc<Mutex<Live>> {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("expected installed root");
    };
    Arc::clone(live)
}

fn find_button(runner: &RuneScreenRunner, label: &str) -> Option<ElementInfo> {
    runner.elements().into_iter().find(|el| {
        !el.exiting && el.role == "button" && el.label.as_deref() == Some(label)
    })
}

fn seed_project_workspace(width: f32) -> RuneShellState {
    let mut state = workspace(width);
    let mut repo = heiko_ui_state::catalog::Repo::new("work", "/work");
    repo.trunk = Some("main".into());
    let repo_id = repo.id.clone();
    state.apply_host_update(
        &HostUpdate::catalog(heiko_ui_state::catalog::Catalog {
            repos: vec![repo],
            projects: vec![heiko_ui_state::catalog::Project::new(
                "work",
                "Work",
                [repo_id],
            )],
            ..Default::default()
        }),
        0,
    );
    state
}

#[test]
fn client_transcript_text_preserves_plugin_owner_isolation_markdown_and_link_gate()
 {
    install_text_plugins(true, true, 1, true);
    let mut state = seed_project_workspace(1280.0);

    let safe_url = "https://example.com/docs/transcript-rich-text";
    let js_url = "javascript:alert(1)";
    let file_url = "file:///etc/passwd";

    let mut run =
        RunView::new(RunId("run-rich".into()), "Rich text run", "coder", "m")
            .in_project("work", "work");
    run.items = vec![
        Item::User("Inspect the markdown output".into()),
        Item::Text(format!(
            "## Release Notes\n\nChecked `core.engine` with **zero errors** 日本語.\n\n| Metric | Value |\n|---|---|\n| `pass` | 100% |\n\n[Safe docs]({safe_url}) · [Bad JS]({js_url}) · [Bad File]({file_url})"
        )),
        Item::Anchor {
            plugin: ANCHOR_PLUGIN.into(),
            key: "anc-1".into(),
            by: Some(ANCHOR_PLUGIN.into()),
        },
        Item::Retry {
            attempt: 2,
            delay: Duration::from_secs(5),
            error: "429 rate limited".into(),
        },
        Item::Stop {
            stop: StopReason::Cancelled,
            turns: 1,
            tokens: 120,
            cost: 0.0,
            plugin_cost: 0.0,
        },
    ];
    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
    state.navigate_workspace(Route::Run(RunId("run-rich".into())));
    install_transcript_text_root(&mut state);
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::new(state, (1280.0, 844.0));

    // Active root owner is heiko-default-root.
    assert!(matches!(
        &runner.state().window_root,
        ActiveRoot::Installed { id, .. }
            if id.package.as_str() == "heiko-default-root"
                && id.contribution.as_str() == "window"
    ));

    // Markdown rendered natively: no raw syntax tokens, formatted text present.
    let texts: Vec<String> = runner
        .elements()
        .into_iter()
        .filter_map(|el| (!el.exiting).then_some(el.text).flatten())
        .collect();
    assert!(
        texts.iter().any(|t| t.contains("Release Notes")),
        "rendered heading missing: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t.contains("core.engine")),
        "rendered inline code missing: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t.contains("zero errors")),
        "rendered bold text missing: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t.contains("日本語")),
        "rendered unicode missing: {texts:?}"
    );
    assert!(
        !texts.iter().any(|t| t.contains("## Release Notes")
            || t.contains("**zero errors**")
            || t.contains("`core.engine`")),
        "raw markdown syntax leaked into rendered text: {texts:?}"
    );

    // USER_MESSAGE plugin owner isolation.
    runner.state_mut().take_workspace_events();
    let user_btn = find_button(&runner, "User Plugin Act")
        .expect("USER_MESSAGE plugin button");
    runner.click(user_btn.key.as_deref().unwrap()).unwrap();
    let events = runner.state_mut().take_workspace_events();
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::PluginAct { plugin, .. }
                if plugin == USER_MSG_PLUGIN
        )),
        "USER_MESSAGE action must keep plugin owner {USER_MSG_PLUGIN}, got {events:?}"
    );

    // TRANSCRIPT anchor plugin owner isolation.
    runner.state_mut().take_workspace_events();
    let anchor_btn = find_button(&runner, "Anchor Action v1")
        .expect("TRANSCRIPT anchor plugin button");
    runner.click(anchor_btn.key.as_deref().unwrap()).unwrap();
    let events = runner.state_mut().take_workspace_events();
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::PluginAct { plugin, .. }
                if plugin == ANCHOR_PLUGIN
        )),
        "TRANSCRIPT anchor action must keep plugin owner {ANCHOR_PLUGIN}, got {events:?}"
    );

    // CONTEXT plugin owner isolation.
    runner.state_mut().take_workspace_events();
    let ctx_btn =
        find_button(&runner, "Context Action").expect("CONTEXT plugin button");
    runner.click(ctx_btn.key.as_deref().unwrap()).unwrap();
    let events = runner.state_mut().take_workspace_events();
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::PluginAct { plugin, .. }
                if plugin == CONTEXT_PLUGIN
        )),
        "CONTEXT action must keep plugin owner {CONTEXT_PLUGIN}, got {events:?}"
    );

    // Link scheme gate: permitted link opens via DesktopAction::OpenUrl,
    // javascript: and file: are rejected.
    runner.state_mut().take_desktop_actions();
    let (safe_binding, js_link_id, file_link_id, assistant_id) = {
        let live = current(&runner);
        let live = live.lock().unwrap();
        let text_view = live
            .input
            .as_ref()
            .and_then(|input| input.transcript_text.as_ref())
            .expect("transcript_text input");
        let assistant = text_view
            .view
            .rows
            .iter()
            .find(|row| matches!(row.kind, TextRowKind::Assistant { .. }))
            .expect("assistant row");
        let TextRowKind::Assistant { links, .. } = &assistant.kind else {
            unreachable!();
        };
        let safe = links.iter().find(|l| l.url == safe_url).unwrap();
        let js = links.iter().find(|l| l.url == js_url).unwrap();
        let file = links.iter().find(|l| l.url == file_url).unwrap();
        assert!(safe.permitted);
        assert!(!js.permitted);
        assert!(!file.permitted);
        let safe_binding = text_view
            .view
            .bind(Action::OpenLink {
                item: assistant.id.clone(),
                link_id: safe.id.clone(),
                url: safe.url.clone(),
            })
            .expect("permitted link binds");
        assert!(
            text_view
                .view
                .bind(Action::OpenLink {
                    item: assistant.id.clone(),
                    link_id: js.id.clone(),
                    url: js.url.clone(),
                })
                .is_none()
        );
        assert!(
            text_view
                .view
                .bind(Action::OpenLink {
                    item: assistant.id.clone(),
                    link_id: file.id.clone(),
                    url: file.url.clone(),
                })
                .is_none()
        );
        (
            safe_binding,
            js.id.clone(),
            file.id.clone(),
            assistant.id.clone(),
        )
    };

    // Apply permitted binding -> exact OpenUrl desktop action.
    {
        let live = current(&runner);
        let live = live.lock().unwrap();
        let text_view = live
            .input
            .as_ref()
            .unwrap()
            .transcript_text
            .as_ref()
            .unwrap();
        assert!(text_view.apply(runner.state_mut(), &safe_binding));
    }
    assert_eq!(
        runner.state_mut().take_desktop_actions(),
        vec![DesktopAction::OpenUrl(safe_url.to_owned())]
    );

    // Forged unsupported scheme bindings cannot pass apply().
    {
        let live = current(&runner);
        let live = live.lock().unwrap();
        let text_view = live
            .input
            .as_ref()
            .unwrap()
            .transcript_text
            .as_ref()
            .unwrap();
        for (link_id, url) in [(js_link_id, js_url), (file_link_id, file_url)] {
            let forged = heiko_ui_client::transcript_text::Binding {
                run: text_view.view.run.clone(),
                revision: text_view.view.revision.clone(),
                action: Action::OpenLink {
                    item: assistant_id.clone(),
                    link_id,
                    url: url.to_owned(),
                },
            };
            assert!(!text_view.apply(runner.state_mut(), &forged));
        }
    }
    assert!(runner.state_mut().take_desktop_actions().is_empty());
}

#[test]
fn client_transcript_text_reorder_and_stale_anchor_revision_invalidation() {
    install_text_plugins(false, true, 1, false);
    let mut state = seed_project_workspace(1280.0);

    let url_a = "https://example.com/target-a";
    let url_b = "https://example.com/target-b";

    let mut run =
        RunView::new(RunId("run-rev".into()), "Revision run", "coder", "m")
            .in_project("work", "work");
    run.status = ViewRunStatus::Interrupted;
    run.items = vec![
        Item::Text(format!("First [Alpha]({url_a})")),
        Item::Text(format!("Second [Beta]({url_b})")),
        Item::Anchor {
            plugin: ANCHOR_PLUGIN.into(),
            key: "anc-rev".into(),
            by: Some(ANCHOR_PLUGIN.into()),
        },
    ];
    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
    state.navigate_workspace(Route::Run(RunId("run-rev".into())));
    install_transcript_text_root(&mut state);

    let mut runner = RuneScreenRunner::new(state, (1280.0, 844.0));

    // Trailing RunStatus::Interrupted notice is present when last item is not Stop.
    {
        let live = current(&runner);
        let live = live.lock().unwrap();
        let view = &live
            .input
            .as_ref()
            .unwrap()
            .transcript_text
            .as_ref()
            .unwrap()
            .view;
        assert!(
            view.rows.iter().any(|row| matches!(
                &row.kind,
                TextRowKind::Notice { label, .. } if label == "Run interrupted"
            )),
            "expected trailing Run interrupted notice"
        );
    }

    // Record pre-reorder link binding and anchor revision.
    let (old_binding_a, old_id_a, old_id_b, old_anchor_rev) = {
        let live = current(&runner);
        let live = live.lock().unwrap();
        let view = &live
            .input
            .as_ref()
            .unwrap()
            .transcript_text
            .as_ref()
            .unwrap()
            .view;
        let row_a = &view.rows[0];
        let row_b = &view.rows[1];
        let TextRowKind::Assistant { links, .. } = &row_a.kind else {
            panic!("expected assistant row A");
        };
        let binding_a = view
            .bind(Action::OpenLink {
                item: row_a.id.clone(),
                link_id: links[0].id.clone(),
                url: url_a.into(),
            })
            .expect("binding A");
        let anchor_rev = view
            .rows
            .iter()
            .find_map(|row| match &row.kind {
                TextRowKind::Anchor {
                    anchor_revision, ..
                } => Some(anchor_revision.clone()),
                _ => None,
            })
            .expect("anchor row");
        (binding_a, row_a.id.clone(), row_b.id.clone(), anchor_rev)
    };

    // Reorder rows A and B and revise the anchor to v2.
    TEXT_FIXTURES.lock().unwrap().anchor_version = 2;
    runner.state_mut().update_workspace(|ws| {
        let run = ws
            .synced
            .runs
            .iter_mut()
            .find(|r| r.id.0.as_ref() == "run-rev")
            .unwrap();
        run.items.swap(0, 1);
        ((), Vec::new())
    });
    runner.invalidate();
    runner.settle();

    // After reorder: each logical item keeps its own source/target link,
    // stale binding from previous revision is rejected, and anchor_revision updated.
    {
        let live = current(&runner);
        let live = live.lock().unwrap();
        let text_view = live
            .input
            .as_ref()
            .unwrap()
            .transcript_text
            .as_ref()
            .unwrap();
        assert!(!text_view.admits(&old_binding_a));
        assert_eq!(text_view.view.rows[0].id, old_id_b);
        assert_eq!(text_view.view.rows[1].id, old_id_a);
        let TextRowKind::Assistant { links: links_b, .. } =
            &text_view.view.rows[0].kind
        else {
            panic!("expected assistant row B");
        };
        let TextRowKind::Assistant { links: links_a, .. } =
            &text_view.view.rows[1].kind
        else {
            panic!("expected assistant row A");
        };
        assert_eq!(links_b[0].url, url_b);
        assert_eq!(links_a[0].url, url_a);
        let new_anchor_rev = text_view
            .view
            .rows
            .iter()
            .find_map(|row| match &row.kind {
                TextRowKind::Anchor {
                    anchor_revision, ..
                } => Some(anchor_revision.clone()),
                _ => None,
            })
            .expect("revised anchor row");
        assert_ne!(new_anchor_rev, old_anchor_rev);
    }

    // Old v1 anchor button is gone; v2 anchor button is active.
    assert!(find_button(&runner, "Anchor Action v1").is_none());
    let v2_btn = find_button(&runner, "Anchor Action v2")
        .expect("revised v2 anchor button");
    runner.state_mut().take_workspace_events();
    runner.click(v2_btn.key.as_deref().unwrap()).unwrap();
    let events = runner.state_mut().take_workspace_events();
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::PluginAct { plugin, .. }
                if plugin == ANCHOR_PLUGIN
        )),
        "revised anchor action must fire under {ANCHOR_PLUGIN}"
    );

    // Withdraw anchor plugin -> anchor button disappears cleanly.
    TEXT_FIXTURES.lock().unwrap().show_anchor = false;
    runner.invalidate();
    runner.settle();
    assert!(find_button(&runner, "Anchor Action v2").is_none());
}
