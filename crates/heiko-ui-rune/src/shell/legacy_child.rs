//! Places a host-built plugin subtree without transferring its callbacks.

use std::{
    collections::BTreeMap,
    rc::Rc,
    sync::{
        Arc,
        Weak,
        atomic::{AtomicU64, Ordering},
    },
};

use heiko_ui_client::{Revision, binding::MountId};
use heiko_ui_plugin::tree::Node;
use heiko_ui_state::{
    pairing::ClientScope,
    plugins::Origin,
    route::PROJECT_PARAM,
};
use rune::{El, text};

use super::{ContentFrame, root::ActiveRoot};
use crate::{RuneShellState, plugins};

static NEXT_FETCH_NAMESPACE: AtomicU64 = AtomicU64::new(1);
const FETCH_PREFIX: &str = "heiko-client-child/";

/// Native scope of a subtree already supplied by a legacy plugin.
#[derive(Clone)]
pub struct Scope {
    pub plugin: &'static str,
    pub project: String,
    pub origin: Origin,
}

#[derive(Clone)]
struct Child {
    mount: MountId,
    scope: Scope,
    peer: Option<ClientScope>,
    revision: Revision,
    view: Result<Arc<Node>, ()>,
    instance: u64,
    fetch_namespace: u64,
}

#[derive(Clone, Default)]
pub(crate) struct Children {
    by_name: BTreeMap<String, Child>,
}

impl Child {
    fn eligible(&self, state: &RuneShellState, project: Option<&str>) -> bool {
        project == Some(self.scope.project.as_str())
            && self.peer == state.client_scope
            && state
                .plugins
                .iter()
                .find(|plugin| plugin.name == self.scope.plugin)
                .is_none_or(|plugin| plugin.enabled)
    }

    fn prefix(&self) -> String {
        format!("{FETCH_PREFIX}{}/", self.fetch_namespace)
    }

    fn permits(&self, state: &RuneShellState) -> bool {
        if state.client_consent.offer.is_some() {
            return false;
        }
        state.with_workspace(|workspace| {
            let project = workspace.active_project_id();
            self.eligible(state, project.as_ref().map(|id| id.as_str()))
                && self.scope.origin.run.as_ref().is_none_or(|run| {
                    workspace.route().run() == Some(run)
                        && workspace.synced.runs.iter().any(|candidate| {
                            &candidate.id == run
                                && workspace.run_in_active_project(candidate)
                        })
                })
        })
    }
}

fn valid(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.len() <= limit
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

fn allocate_fetch_namespace() -> Option<u64> {
    NEXT_FETCH_NAMESPACE
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
            current.checked_add(1)
        })
        .ok()
}

impl RuneShellState {
    /// Registers one native child from a provider's existing view or point.
    pub fn mount_legacy_child(
        &mut self,
        slot: &str,
        scope: Scope,
        revision: Revision,
        view: Result<Node, ()>,
    ) -> Result<MountId, String> {
        if matches!(slot, "base" | "composer" | "page")
            || slot.starts_with("status/")
            || slot.starts_with("native/")
            || !valid(slot, 128)
            || !valid(scope.project.as_str(), 1024)
            || !valid(revision.as_str(), 1024)
            || heiko_ui_state::plugins::registry()
                .get(scope.plugin)
                .is_none()
        {
            return Err("invalid legacy child owner, slot, or revision".into());
        }
        if self.legacy_children.by_name.len() >= 64 {
            return Err("legacy child slot limit reached".into());
        }
        if self.legacy_children.by_name.contains_key(slot) {
            return Err(format!(
                "legacy child slot {slot:?} is already mounted"
            ));
        }
        if scope
            .origin
            .params
            .get(PROJECT_PARAM)
            .is_some_and(|project| project != &scope.project)
        {
            return Err("legacy child origin names a different project".into());
        }
        let mount =
            MountId::allocate().map_err(|error| format!("{error:?}"))?;
        let fetch_namespace = allocate_fetch_namespace()
            .ok_or("legacy child mount space exhausted")?;
        self.legacy_children.by_name.insert(
            slot.to_owned(),
            Child {
                mount,
                scope,
                peer: self.client_scope.clone(),
                revision,
                view: view.map(Arc::new),
                instance: fetch_namespace,
                fetch_namespace,
            },
        );
        Ok(mount)
    }

    /// Publishes a replacement for this child only, refusing a stale source.
    pub fn update_legacy_child(
        &mut self,
        mount: MountId,
        expected: &Revision,
        next: Revision,
        view: Result<Node, ()>,
    ) -> bool {
        if next == *expected || !valid(next.as_str(), 1024) {
            return false;
        }
        let Some(child) =
            self.legacy_children.by_name.values_mut().find(|child| {
                child.mount == mount && &child.revision == expected
            })
        else {
            return false;
        };
        let Some(fetch_namespace) = allocate_fetch_namespace() else {
            return false;
        };
        let old = child.prefix();
        let plugin = child.scope.plugin;
        child.revision = next;
        child.view = view.map(Arc::new);
        child.fetch_namespace = fetch_namespace;
        self.drop_legacy_child_fetches(plugin, &old);
        true
    }

    pub fn unmount_legacy_child(&mut self, mount: MountId) -> bool {
        let Some(slot) =
            self.legacy_children
                .by_name
                .iter()
                .find_map(|(slot, child)| {
                    (child.mount == mount).then(|| slot.clone())
                })
        else {
            return false;
        };
        let child = self
            .legacy_children
            .by_name
            .remove(&slot)
            .expect("current slot");
        self.drop_legacy_child_fetches(child.scope.plugin, &child.prefix());
        true
    }

    fn drop_legacy_child_fetches(&mut self, plugin: &str, prefix: &str) {
        self.fetched_trees
            .lock()
            .expect("legacy fetch cache")
            .retain(|(by, key), _| by != plugin || !key.starts_with(prefix));
        self.pending_fetches
            .lock()
            .expect("legacy fetch queue")
            .retain(|(by, key, _)| by != plugin || !key.starts_with(prefix));
    }

    pub(crate) fn accepts_legacy_child_fetch(
        &self,
        plugin: &str,
        key: &str,
    ) -> bool {
        !key.starts_with(FETCH_PREFIX)
            || self.legacy_children.by_name.values().any(|child| {
                child.scope.plugin == plugin
                    && key.starts_with(&child.prefix())
                    && child.permits(self)
            })
    }

    pub(super) fn legacy_child_slots(
        &self,
        route: &heiko_ui_state::route::Route,
        project: Option<&str>,
    ) -> BTreeMap<String, MountId> {
        self.legacy_children
            .by_name
            .iter()
            .filter(|(_, child)| {
                child.eligible(self, project)
                    && child
                        .scope
                        .origin
                        .run
                        .as_ref()
                        .is_none_or(|run| route.run() == Some(run))
            })
            .map(|(slot, child)| (slot.clone(), child.mount))
            .collect()
    }

    pub(super) fn draw_legacy_child(
        &self,
        mount: MountId,
        installation: u64,
        placement: &Arc<()>,
        frame: &ContentFrame<'_>,
    ) -> El {
        let Some((slot, child)) = self
            .legacy_children
            .by_name
            .iter()
            .find(|(_, child)| child.mount == mount)
            .filter(|(_, child)| child.permits(self))
        else {
            return text("Plugin view is unavailable");
        };
        let Ok(node) = &child.view else {
            return text(format!(
                "Plugin view {} is unavailable",
                child.scope.plugin
            ));
        };
        let slot = slot.clone();
        let view_id = format!("client-legacy-child-{slot}-{}", child.instance);
        let revision = child.revision.clone();
        let placement = Arc::downgrade(placement);
        let route = self.with_workspace(|workspace| workspace.route().clone());
        let permitted = Rc::new(move |state: &RuneShellState| {
            state.legacy_child_live(
                &slot,
                mount,
                &revision,
                installation,
                &placement,
            ) && state.with_workspace(|workspace| workspace.route() == &route)
        });
        plugins::plugin_tree_scoped(
            self,
            child.scope.plugin,
            &view_id,
            node,
            child.scope.origin.clone(),
            frame.viewport.0,
            Some(frame.mount_modal),
            plugins::TreeScope {
                permits: permitted,
                fetch_prefix: child.prefix(),
                setup_scope: None,
            },
        )
    }

    fn legacy_child_live(
        &self,
        slot: &str,
        mount: MountId,
        revision: &Revision,
        installation: u64,
        placement: &Weak<()>,
    ) -> bool {
        placement.strong_count() > 0
            && !super::uses_native_route(self)
            && matches!(&self.window_root, ActiveRoot::Installed { installation: active, .. } if *active == installation)
            && self.legacy_children.by_name.get(slot).is_some_and(|child| {
                child.mount == mount
                    && &child.revision == revision
                    && child.permits(self)
            })
    }
}

#[cfg(test)]
mod tests {
    use heiko_agent::tool::RunId;
    use heiko_ui_client::{
        ApiVersion,
        ClientContribution,
        ContributionId,
        PackageId,
    };
    use heiko_ui_plugin::{
        Manifest,
        Registry,
        UiPlugin,
        ViewCx,
        tree::{ButtonSize, Kind},
    };
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        route::Route,
        update::HostUpdate,
        view::RunView,
        workspace::WorkspaceEvent,
    };
    use rune::Ime;
    use serde_json::{Value, json};

    use super::*;
    use crate::{RuneScreenRunner, shell::root};

    struct Panel(&'static str);

    impl UiPlugin for Panel {
        type State = ();
        type Data = ();
        type ProjectData = ();
        type Settings = ();

        fn name(&self) -> &'static str {
            self.0
        }

        fn declaration(&self) -> heiko_ui_plugin::Declaration {
            heiko_ui_plugin::Declaration::default()
        }

        fn manifest(&self) -> Manifest<Self> {
            Manifest::new()
        }

        fn on_action(
            &self,
            action: &str,
            args: &Value,
            view: &mut ViewCx<'_, Self>,
        ) {
            view.handle.act(json!({
                "name": action,
                "args": args,
                "params": view.params,
                "run": view.run.map(|run| run.id.0.as_ref()),
                "project": view.run.map(|run| run.project.as_str()),
            }));
        }
    }

    fn view(id: &str, marker: &str) -> Node {
        Node::stack([
            Node::text(marker),
            Node::button(
                "Same button",
                Kind::Primary,
                ButtonSize::Small,
                id,
                json!({"id": id}),
            ),
            Node::Input {
                id: "draft".into(),
                placeholder: Some("Native draft".into()),
                multiline: false,
                submit: None,
                keep: true,
                secret: false,
                local: true,
                focus: None,
            },
            Node::Fetched {
                key: "details".into(),
                fetch: json!({"fetch": id}),
            },
        ])
    }

    fn base() -> (RuneShellState, MountId, MountId) {
        heiko_ui_state::plugins::install_if_unset(|| {
            Registry::new()
                .with(Panel("legacy-left"))
                .with(Panel("legacy-right"))
        });
        let mut state = RuneShellState::new_workspace(1000.0);
        state.apply_host_update(
            &HostUpdate::catalog(Catalog {
                projects: vec![
                    Project::new("work", "Work", []),
                    Project::new("home", "Home", []),
                ],
                ..Default::default()
            }),
            0,
        );
        let run = RunId("work-run".into());
        state.apply_host_update(
            &HostUpdate::Run(Box::new(
                RunView::new(run.clone(), "In progress", "coder", "model")
                    .in_project("work", "work"),
            )),
            0,
        );
        state.select_workspace_project(&"work".into());
        state.navigate_workspace(Route::Run(run.clone()));
        state.take_workspace_events();

        let mut add = |slot, plugin, marker| {
            state
                .mount_legacy_child(
                    slot,
                    Scope {
                        plugin,
                        project: "work".into(),
                        origin: Origin {
                            run: Some(run.clone()),
                            params: BTreeMap::from([(
                                "filter".into(),
                                format!("{slot} scope"),
                            )]),
                        },
                    },
                    Revision::new("v1"),
                    Ok(view(slot, marker)),
                )
                .unwrap()
        };
        let left = add("left", "legacy-left", "Left source");
        let right = add("right", "legacy-right", "Right source");
        (state, left, right)
    }

    fn install(
        runner: &mut RuneScreenRunner,
        package: &str,
        layout: &str,
    ) -> Result<(), root::Error> {
        let mut roots = root::Catalog::default();
        let id = ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new(package),
            contribution: ContributionId::new("window"),
        };
        let source = format!(
            r#"
local ui = require("heiko").ui
return ui.root {{ id = "window", render = function(window, nav, _, children)
    {layout}
end }}
"#
        );
        roots.register_luau(
            id.clone(),
            1,
            [("client".into(), source)].into(),
            "client".into(),
        )?;
        runner.choose_root(&roots, &root::Choice::Installed(id))
    }

    fn press(runner: &mut RuneScreenRunner, index: usize) {
        let mut controls = runner
            .elements()
            .into_iter()
            .filter(|element| {
                !element.exiting
                    && element.role == "button"
                    && element.label.as_deref() == Some("Same button")
            })
            .collect::<Vec<_>>();
        controls.sort_by(|a, b| a.rect[1].total_cmp(&b.rect[1]));
        let [x, y, width, height] = controls[index].rect;
        runner.click_xy(x + width / 2.0, y + height / 2.0);
    }

    fn action(events: Vec<WorkspaceEvent>, slot: &str) {
        let expected = json!({
            "name": slot,
            "args": {"id": slot},
            "params": {"filter": format!("{slot} scope")},
            "run": "work-run",
            "project": "work",
        });
        assert!(
            matches!(events.as_slice(),
                [WorkspaceEvent::PluginAct { plugin, action, asker: None, request: None, setup_scope: None }]
                    if plugin == &format!("legacy-{slot}") && action == &expected
            ),
            "{events:?}"
        );
    }

    const REVERSE: &str = r#"
return ui.stack({
    children.right or ui.text("Right removed"),
    children.left or ui.text("Left removed"),
    ui.button("Recover layout", nav.go({route = "new_run"}))
})
"#;

    fn refresh(runner: &mut RuneScreenRunner) {
        runner.invalidate();
        runner.settle();
    }

    #[test]
    fn client_legacy_contribution_reorders_without_transferring_actions_or_drafts()
     {
        let (state, left, _) = base();
        let mut runner = RuneScreenRunner::new(state, (1000.0, 840.0));
        install(&mut runner, "custom-order", REVERSE).unwrap();
        let fetches = runner
            .state_mut()
            .take_workspace_events()
            .into_iter()
            .filter_map(|event| match event {
                WorkspaceEvent::PluginFetch {
                    plugin,
                    key,
                    action,
                } => Some((plugin, key, action)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(fetches.len(), 2, "{fetches:?}");
        for (slot, (plugin, _, request)) in
            ["right", "left"].into_iter().zip(&fetches)
        {
            assert_eq!(plugin, &format!("legacy-{slot}"));
            assert_eq!(request, &json!({"fetch": slot}));
        }

        press(&mut runner, 0);
        action(runner.state_mut().take_workspace_events(), "right");
        press(&mut runner, 1);
        action(runner.state_mut().take_workspace_events(), "left");
        runner
            .click("plugin-input-legacy-right-draft.draft")
            .unwrap();
        runner.ime(Ime::Commit("private draft".into()));
        let right = Arc::clone(
            runner.state().legacy_children.by_name["right"]
                .view
                .as_ref()
                .unwrap(),
        );

        assert!(runner.state_mut().update_legacy_child(
            left,
            &Revision::new("v1"),
            Revision::new("v2"),
            Ok(view("left", "Fresh left"))
        ));
        assert!(!runner.state_mut().update_legacy_child(
            left,
            &Revision::new("v1"),
            Revision::new("stale"),
            Err(())
        ));
        refresh(&mut runner);
        assert!(Arc::ptr_eq(
            &right,
            runner.state().legacy_children.by_name["right"]
                .view
                .as_ref()
                .unwrap()
        ));
        let fields = &runner.state().plugin_inputs;
        assert!(fields.values().any(|edit| edit.text == "private draft"));
        assert!(
            runner
                .elements()
                .iter()
                .any(|element| element.text.as_deref() == Some("Fresh left"))
        );
        let updates = runner.state_mut().take_workspace_events();
        assert!(
            matches!(updates.as_slice(), [WorkspaceEvent::PluginFetch { plugin, action, .. }] if plugin == "legacy-left" && *action == json!({"fetch": "left"})),
            "{updates:?}"
        );
        for ((plugin, key, _), marker) in
            fetches.iter().zip(["Fetched right", "Obsolete left"])
        {
            runner.state_mut().apply_host_update(
                &HostUpdate::PluginFetched {
                    plugin: plugin.clone(),
                    key: key.clone(),
                    reply: json!({"tree": Node::text(marker)}),
                },
                3,
            );
        }
        refresh(&mut runner);
        let shown = runner.elements();
        assert!(
            shown
                .iter()
                .any(|el| el.text.as_deref() == Some("Fetched right"))
        );
        assert!(
            shown
                .iter()
                .all(|el| el.text.as_deref() != Some("Obsolete left"))
        );
    }

    #[test]
    fn client_legacy_contribution_refuses_clone_inspection_and_stale_placement()
    {
        let (state, left, right) = base();
        let mut runner = RuneScreenRunner::new(state, (1000.0, 840.0));
        install(&mut runner, "original", REVERSE).unwrap();
        runner.state_mut().take_workspace_events();
        assert!(install(&mut runner, "duplicate", "local copy = children.left; return ui.stack({copy, children.left})").is_err());
        assert!(
            install(
                &mut runner,
                "inspect",
                "return children.right.handler('left', {})"
            )
            .is_err()
        );
        press(&mut runner, 0);
        action(runner.state_mut().take_workspace_events(), "right");

        let ActiveRoot::Installed { installation, .. } =
            runner.state().window_root
        else {
            panic!("expected installed root");
        };
        let placement = Arc::new(());
        let captured = Arc::downgrade(&placement);
        let v1 = Revision::new("v1");
        assert!(runner.state().legacy_child_live(
            "left",
            left,
            &v1,
            installation,
            &captured
        ));
        assert!(!runner.state().legacy_child_live(
            "left",
            right,
            &v1,
            installation,
            &captured
        ));
        assert!(runner.state_mut().update_legacy_child(
            left,
            &v1,
            Revision::new("v2"),
            Err(())
        ));
        assert!(!runner.state().legacy_child_live(
            "left",
            left,
            &v1,
            installation,
            &captured
        ));
        // The frame still carries the old button before Rune processes the click.
        press(&mut runner, 1);
        assert!(runner.state_mut().take_workspace_events().is_empty());
        let recover = runner
            .elements()
            .into_iter()
            .find(|element| element.label.as_deref() == Some("Recover layout"))
            .and_then(|element| element.key)
            .expect("recovery control remains mounted");
        assert!(
            runner
                .elements()
                .iter()
                .any(|element| element.text.as_deref()
                    == Some("Plugin view legacy-left is unavailable"))
        );
        assert!(
            runner
                .elements()
                .iter()
                .any(|element| element.label.as_deref()
                    == Some("Recover layout"))
        );
        press(&mut runner, 0);
        action(runner.state_mut().take_workspace_events(), "right");

        assert!(runner.state_mut().unmount_legacy_child(left));
        assert!(!runner.state().legacy_child_live(
            "left",
            left,
            &Revision::new("v2"),
            installation,
            &captured
        ));
        assert!(!runner.state_mut().unmount_legacy_child(left));
        drop(placement);
        assert!(!runner.state().legacy_child_live(
            "right",
            right,
            &v1,
            installation,
            &captured
        ));
        refresh(&mut runner);
        assert!(
            runner
                .elements()
                .iter()
                .any(|element| element.text.as_deref() == Some("Left removed"))
        );
        assert!(runner.state_mut().take_client_submissions().is_empty());
        assert!(runner.state_mut().take_workspace_events().is_empty());
        runner.click(&recover).unwrap();
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::NewRun
        );
    }
}
