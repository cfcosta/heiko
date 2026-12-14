//! Native status and controls for phone submissions, independent of a client root.

use heiko_ui_client::operation::OperationId;
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, Type, Weight, sp, text_style, text_style_weighted},
};
use heiko_ui_state::{
    client_operations::State,
    pairing::{ClientAction, PairRequest, PairStep},
    route::Route,
    workspace::WorkspaceEvent,
};
use rune::{El, col, row, text};

use crate::state::RuneShellState;

const HEADING: &str = "Project changes";

fn status(state: &State) -> Option<&'static str> {
    Some(match state {
        State::Queued => "Waiting to send",
        State::Waiting => "Waiting for outcome",
        State::AppliedAwaitingRefresh(_) => "Applied, waiting for refresh",
        State::Complete(_) => return None,
        State::Rejected(_) => "Rejected",
        State::Conflict(_) => "Conflict",
        State::NeedsReview => "Needs review",
    })
}

pub(super) fn entry(state: &RuneShellState, theme: &Theme) -> Option<El> {
    if state.client_scope.is_none()
        || state.with_workspace(|ws| {
            matches!(ws.route(), Route::Pair(_) | Route::Setup(_))
        })
    {
        return None;
    }
    let count = state
        .client_operations
        .values()
        .filter(|notice| status(&notice.state).is_some())
        .count();
    if count == 0 {
        return None;
    }
    Some(
        pieces::btn(HEADING, BtnKind::Secondary, BtnSize::Touch, theme)
            .key("pending-changes-open")
            .label(format!("Project changes, {count} pending"))
            .focusable(true)
            .press_on_return()
            .on_press(|state: &mut RuneShellState| {
                let step = state.with_workspace(|ws| {
                    if ws.pairing.tries > 0 {
                        PairStep::Unreachable
                    } else {
                        PairStep::Paired
                    }
                });
                state.navigate_workspace(Route::Pair(step));
            }),
    )
}

pub(super) fn section(state: &RuneShellState, theme: &Theme) -> Option<El> {
    let scope = state.client_scope.as_ref()?;
    let mut changes = state
        .client_operations
        .iter()
        .filter_map(|(id, notice)| {
            Some((*id, &notice.state, status(&notice.state)?))
        })
        .peekable();
    let heading = text(HEADING)
        .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
        .color(theme.muted);
    let mut section = col().w_full().min_w(0.0).gap(sp(2.0)).child(heading);
    if changes.peek().is_none() {
        return Some(
            section.child(summary("No pending project changes", theme)),
        );
    }
    if changes.clone().any(|(_, state, _)| *state == State::Queued) {
        section = section.child(
            pieces::btn("Send now", BtnKind::Secondary, BtnSize::Medium, theme)
                .key("pending-changes-retry")
                .focusable(true)
                .press_on_return()
                .on_press(|state: &mut RuneShellState| {
                    state.update_workspace(|_| {
                        ((), vec![WorkspaceEvent::Pair(PairRequest::Retry)])
                    });
                }),
        );
    }
    if changes
        .clone()
        .any(|(_, state, _)| ClientAction::Discard.allowed(state))
    {
        section = section.child(summary(
            "Discarding a sent request cannot undo changes on the computer.",
            theme,
        ));
    }
    let list = col()
        .key("client-status")
        .role("list")
        .label(HEADING)
        .w_full()
        .min_w(0.0)
        .gap(sp(2.0));
    Some(
        section.child(list.children(changes.map(|(id, state, status)| {
            let key = id.to_string();
            let reference = &key[key.len() - 8..];
            let mut actions = row().gap(sp(2.0));
            for (action, label, kind) in [
                (ClientAction::Lookup, "Check status", BtnKind::Secondary),
                (ClientAction::Discard, "Discard", BtnKind::Danger),
            ] {
                if !action.allowed(state) {
                    continue;
                }
                let scope = scope.clone();
                actions = actions.child(
                    pieces::btn(label, kind, BtnSize::Medium, theme)
                        .key(action_key(id, action))
                        .label(format!(
                            "{label} for project change {reference}"
                        ))
                        .focusable(true)
                        .press_on_return()
                        .on_press(move |state: &mut RuneShellState| {
                            state.update_workspace(|_| {
                                (
                                    (),
                                    vec![WorkspaceEvent::Pair(
                                        PairRequest::Client {
                                            scope: scope.clone(),
                                            operation: id,
                                            action,
                                        },
                                    )],
                                )
                            });
                        }),
                );
            }
            col()
                .key(format!("client-status-{id}"))
                .role("listitem")
                .label(format!("Project change {reference}, {status}"))
                .w_full()
                .min_w(0.0)
                .gap(sp(1.0))
                .child(summary(&format!("Project change {reference}"), theme))
                .child(
                    summary(status, theme)
                        .key(format!("client-status-text-{id}")),
                )
                .child(actions)
        }))),
    )
}

fn summary(message: &str, theme: &Theme) -> El {
    text(message)
        .font(text_style(Type::ENTRY))
        .color(theme.text)
        .wrap()
}

fn action_key(id: OperationId, action: ClientAction) -> String {
    let name = match action {
        ClientAction::Lookup => "lookup",
        ClientAction::Discard => "discard",
    };
    format!("pending-change-{name}-{id}")
}

#[cfg(test)]
mod tests {
    use heiko_crdt::dot::ReplicaId;
    use heiko_ui_client::{
        ApiVersion,
        ClientContribution,
        ContributionId,
        PackageId,
        RecordId,
        RecordRef,
        Revision,
        operation::Resource,
    };
    use heiko_ui_state::{
        client_operations::{Notice, Rejection, Target},
        pairing::ClientScope,
        workspace::headless::HeadlessWorkspace,
    };
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    use super::*;
    use crate::shell::{
        root::{Catalog, Choice},
        view,
    };

    const CANARY: &str = "private-raw-payload-9ae7db";

    fn notice(id: OperationId, delivery: u64, state: State) -> Notice {
        Notice {
            id,
            delivery,
            target: Target {
                provider: PackageId::new(CANARY),
                service: CANARY.into(),
                project: CANARY.into(),
                record: RecordId::new(CANARY),
            },
            state,
        }
    }

    fn frame(runtime: &mut Runtime<RuneShellState>) {
        runtime.invalidate();
        runtime.frame(0.0);
        runtime.settle_all();
        runtime.frame(1.0 / 60.0);
    }

    fn node<'a>(
        tree: &'a serde_json::Value,
        key: &str,
    ) -> Option<&'a serde_json::Value> {
        if tree["key"] == key {
            return Some(tree);
        }
        tree["children"]
            .as_array()?
            .iter()
            .find_map(|child| node(child, key))
    }

    fn root(name: &str) -> ClientContribution {
        ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new(name),
            contribution: ContributionId::new("root"),
        }
    }

    #[test]
    fn client_native_pending_keeps_keyboard_selection_and_private_references_across_roots()
     {
        let mut workspace =
            HeadlessWorkspace::new(ReplicaId::from_bytes([3; 16]));
        workspace.navigate(Route::inbox());
        let mut state = RuneShellState::from_workspace(workspace, 390.0);
        let scope = ClientScope {
            host: ReplicaId::from_bytes([4; 16]),
            pairing: "test-pairing".into(),
        };
        state.client_scope = Some(scope.clone());
        let first = "01751431-1111-7000-8000-0000abcde123".parse().unwrap();
        let second = "01751431-2222-7000-8000-0000abcde123".parse().unwrap();
        state
            .client_operations
            .insert(first, notice(first, 3, State::Waiting));
        state
            .client_operations
            .insert(second, notice(second, 4, State::Waiting));

        let mut catalog = Catalog::default();
        let broken = root("broken");
        catalog
            .register_luau(
                broken.clone(),
                1,
                [("client".into(), "error('bad package')".into())].into(),
                "client".into(),
            )
            .unwrap();
        assert!(
            state
                .choose_root(&catalog, &Choice::Installed(broken))
                .is_err()
        );

        let mut runtime =
            Runtime::new(state, view, (390.0, 930.0), Env::new(true, 1.0));
        runtime.set_full_keyboard_access(true);
        frame(&mut runtime);
        runtime
            .try_click("pending-changes-open")
            .expect("native entry with no client root");
        frame(&mut runtime);
        let initial = root("initial");
        catalog
            .register_luau(
                initial.clone(),
                1,
                [(
                    "client".into(),
                    r#"local ui = require("heiko").ui
return ui.root { id = "root", render = function(_, _, _, children)
    local controls = children["native/pairing-controls"]
    if controls then
        return ui.stack({ ui.text("initial-root"), controls })
    end
    return ui.text("initial-root")
end }"#
                        .into(),
                )]
                .into(),
                "client".into(),
            )
            .unwrap();
        runtime
            .state
            .choose_root(&catalog, &Choice::Installed(initial))
            .unwrap();
        frame(&mut runtime);
        runtime.state.take_workspace_events();
        let lookup = action_key(second, ClientAction::Lookup);
        let first_lookup = action_key(first, ClientAction::Lookup);

        let tree = runtime.accessibility_json();
        assert_eq!(node(&tree, "client-status").unwrap()["role"], "list");
        let first_name = &node(&tree, &first_lookup).unwrap()["name"];
        assert_eq!(first_name, &node(&tree, &lookup).unwrap()["name"]);
        assert!(!tree.to_string().contains(CANARY));
        assert!(!tree.to_string().contains("Saved"));
        assert!(
            runtime.elements().iter().all(|el| !el
                .text
                .as_deref()
                .unwrap_or("")
                .contains(CANARY))
        );

        let key = |key| KeyEvent {
            key,
            mods: Mods::default(),
        };
        let mut reached = false;
        for _ in 0..24 {
            runtime.key(key(Key::Tab));
            frame(&mut runtime);
            let tree = runtime.accessibility_json();
            if node(&tree, &lookup).unwrap()["states"]
                .as_array()
                .is_some_and(|states| {
                    states.iter().any(|value| value == "focused")
                })
            {
                reached = true;
                break;
            }
        }
        assert!(reached, "second row is reachable by keyboard");
        let resource = Resource {
            provider: PackageId::new(CANARY),
            service: CANARY.into(),
            project: CANARY.into(),
            record: RecordRef {
                id: RecordId::new(CANARY),
                revision: Revision::new(CANARY),
            },
        };
        // The response for an earlier row and the root replacement leave the
        // keyboard on the exact selected ID, despite identical row labels.
        let replacement = root("replacement");
        catalog
            .register_luau(
                replacement.clone(),
                1,
                [(
                    "client".into(),
                    r#"local ui = require("heiko").ui
return ui.root { id = "root", render = function(_, _, _, children)
    local controls = children["native/pairing-controls"]
    if controls then
        return ui.stack({ ui.text("replacement-root"), controls })
    end
    return ui.text("replacement-root")
end }"#
                        .into(),
                )]
                .into(),
                "client".into(),
            )
            .unwrap();
        runtime
            .state
            .client_operations
            .get_mut(&first)
            .unwrap()
            .state = State::AppliedAwaitingRefresh(resource.clone());
        runtime
            .state
            .choose_root(&catalog, &Choice::Installed(replacement))
            .unwrap();
        frame(&mut runtime);
        assert!(runtime.elements().iter().any(
            |el| el.text.as_deref() == Some("Applied, waiting for refresh")
        ));
        let tree = runtime.accessibility_json();
        assert!(!tree.to_string().contains(CANARY));
        assert!(
            node(&tree, &lookup).unwrap()["states"]
                .as_array()
                .is_some_and(|states| states
                    .iter()
                    .any(|value| value == "focused"))
        );
        runtime.key(key(Key::Enter));
        frame(&mut runtime);
        assert_eq!(
            runtime.state.take_workspace_events(),
            [WorkspaceEvent::Pair(PairRequest::Client {
                scope,
                operation: second,
                action: ClientAction::Lookup,
            })]
        );

        for (status, label) in [
            (State::Queued, "Waiting to send"),
            (State::Rejected(Rejection::Denied), "Rejected"),
            (State::Conflict(Some(resource.clone())), "Conflict"),
            (State::NeedsReview, "Needs review"),
        ] {
            runtime
                .state
                .client_operations
                .get_mut(&second)
                .unwrap()
                .state = status;
            frame(&mut runtime);
            assert!(
                runtime
                    .elements()
                    .iter()
                    .any(|el| !el.exiting && el.text.as_deref() == Some(label))
            );
            assert!(!runtime.accessibility_json().to_string().contains(CANARY));
        }
        for notice in runtime.state.client_operations.values_mut() {
            notice.state = State::Complete(resource.clone());
        }
        frame(&mut runtime);
        let tree = runtime.accessibility_json();
        assert!(tree.to_string().contains("No pending project changes"));
        assert!(node(&tree, &lookup).is_none());
    }
}
