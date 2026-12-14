//! Subscription state and exact view keys for a remote plugin page.

use std::collections::BTreeMap;

use heiko_ui_plugin::wire::{Layout, View, ViewKey};
use heiko_ui_state::{WorkspaceEvent, route::Route};

use crate::state::RuneShellState;

mod actions;

pub(crate) fn keys(
    plugin: &str,
    page: &str,
    params: &BTreeMap<String, String>,
    layout: Layout,
) -> [ViewKey; 2] {
    let plugin = plugin.to_owned();
    let page = page.to_owned();
    [
        ViewKey {
            view: View::Page {
                plugin: plugin.clone(),
                page: page.clone(),
                params: params.clone(),
            },
            layout,
        },
        ViewKey {
            view: View::Title {
                plugin,
                page,
                params: params.clone(),
            },
            layout,
        },
    ]
}

#[derive(Clone, Default)]
pub(crate) struct RemoteLegacyPages {
    connected: bool,
    subscribed: Option<[ViewKey; 2]>,
    actions: actions::Actions,
}

impl RuneShellState {
    /// Enables the remote cache in a phone shell, including cold-start offline
    /// rendering before a connection is available.
    pub fn use_remote_legacy_pages(&mut self) {
        self.remote_legacy_pages
            .get_or_insert_with(Default::default);
    }

    /// Resubscribes after a reconnect while keeping the same host's cached page
    /// available for display. The workspace resets the cache on a host change.
    pub fn set_legacy_page_connection(&mut self, connected: bool) {
        if let Some(remote) = &mut self.remote_legacy_pages {
            remote.connected = connected;
            remote.subscribed = None;
            remote.actions.clear();
        }
    }

    pub(crate) fn remote_page_connection(&self) -> Option<bool> {
        self.remote_legacy_pages
            .as_ref()
            .map(|remote| remote.connected)
    }

    pub(crate) fn legacy_page_events(&mut self) -> Vec<WorkspaceEvent> {
        if !self
            .remote_legacy_pages
            .as_ref()
            .is_some_and(|remote| remote.connected)
        {
            return Vec::new();
        }

        let current = self.selected_legacy_page();
        let remote = self
            .remote_legacy_pages
            .as_mut()
            .expect("connected remote pages");
        if remote.subscribed == current {
            return Vec::new();
        }

        remote.actions.clear();
        let mut events = Vec::new();
        if let Some(old) = remote.subscribed.take() {
            events.push(WorkspaceEvent::DropViews(old.into()));
        }
        if let Some(new) = &current {
            events.push(WorkspaceEvent::AskViews(new.to_vec()));
        }
        remote.subscribed = current;
        events
    }

    fn selected_legacy_page(&self) -> Option<[ViewKey; 2]> {
        match self.with_workspace(|workspace| workspace.route().clone()) {
            Route::Plugin {
                plugin,
                page,
                params,
            } if !self.declares_client_page(&plugin, &page) => Some(keys(
                &plugin,
                &page,
                &params,
                Layout::of(self.is_compact(), self.screen_width()),
            )),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use heiko_ui_plugin::{tree::Node, wire::Built};
    use heiko_ui_state::{plugins::registry, update::HostUpdate};

    use super::*;
    use crate::RuneScreenRunner;

    fn route(filter: &str) -> Route {
        Route::Plugin {
            plugin: "not-installed".into(),
            page: "Items".into(),
            params: [("filter".into(), filter.into())].into(),
        }
    }

    fn open(runner: &mut RuneScreenRunner, route: Route) {
        runner.state_mut().navigate_workspace(route);
        runner.invalidate();
        runner.settle();
    }

    fn subscriptions(runner: &mut RuneScreenRunner) -> Vec<WorkspaceEvent> {
        runner
            .state_mut()
            .take_workspace_events()
            .into_iter()
            .filter(|event| {
                matches!(
                    event,
                    WorkspaceEvent::AskViews(_) | WorkspaceEvent::DropViews(_)
                )
            })
            .collect()
    }

    fn requested(event: &WorkspaceEvent) -> Vec<ViewKey> {
        let WorkspaceEvent::AskViews(keys) = event else {
            panic!("expected AskViews, got {event:?}")
        };
        keys.clone()
    }

    fn deliver(
        runner: &mut RuneScreenRunner,
        requested: &[ViewKey],
        title: &str,
        body: &str,
        framed: bool,
    ) {
        let tree = Node::Stack {
            children: vec![
                Node::Text { text: body.into() },
                Node::Button {
                    label: "Publish".into(),
                    action: "dangerous-action".into(),
                    args: serde_json::json!({"resource": "other-host"}),
                    kind: Default::default(),
                    icon: None,
                    size: Default::default(),
                    wide: false,
                },
            ],
        };
        runner.state_mut().apply_host_update(
            &HostUpdate::Views {
                answers: vec![
                    (requested[0].clone(), Built::Page { tree, framed }),
                    (
                        requested[1].clone(),
                        Built::Title {
                            title: title.into(),
                        },
                    ),
                ],
            },
            1,
        );
        runner.invalidate();
        runner.settle();
    }

    fn visible(runner: &RuneScreenRunner, expected: &str) -> bool {
        runner.elements().into_iter().any(|node| {
            !node.exiting
                && (node.text.as_deref() == Some(expected)
                    || node.label.as_deref() == Some(expected))
        })
    }

    fn install_plugin_body_root(state: &mut RuneShellState) {
        let source = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, _, body)
    if window.navigation.route.route == "plugin" then
        if window.phone_navigation then
            return ui.with_header(ui.text(window.phone_navigation.title), body)
        end
        return ui.stack({ body })
    end
    return ui.stack({})
end }
"#;
        let root = heiko_ui_client_luau::root::Root::load(
            heiko_ui_client_luau::Program::v1(
                heiko_ui_client::PackageId::new("legacy-page-test-root"),
                [("client".into(), source.into())].into(),
            ),
            "client".into(),
        )
        .unwrap();
        state.install_local_root(root).unwrap();
    }

    #[test]
    fn client_legacy_page_cache_renders_exact_keys_and_reconciles_subscriptions()
     {
        const CHILD: &str = "HEIKO_LEGACY_PAGE_CACHE_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "legacy_pages::tests::client_legacy_page_cache_renders_exact_keys_and_reconciles_subscriptions", "--nocapture"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("1 passed")
            );
            return;
        }

        assert_eq!(registry().plugins().count(), 0);
        let mut state = RuneShellState::new_workspace(390.);
        state.use_remote_legacy_pages();
        state.set_legacy_page_connection(true);
        install_plugin_body_root(&mut state);
        let mut runner = RuneScreenRunner::new(state, (390., 810.));
        open(&mut runner, route("red"));
        assert!(visible(&runner, "Waiting for the page from your computer."));
        let first = subscriptions(&mut runner);
        assert_eq!(first.len(), 1);
        let red = requested(&first[0]);
        assert_eq!(
            red,
            keys(
                "not-installed",
                "Items",
                &[("filter".into(), "red".into())].into_iter().collect(),
                Layout::of(true, 390.)
            )
        );
        assert!(subscriptions(&mut runner).is_empty());
        deliver(&mut runner, &red, "Red items", "Body for red", true);
        assert!(visible(&runner, "Red items"));
        assert!(visible(&runner, "Body for red"));

        let publish = runner
            .elements()
            .into_iter()
            .find(|info| info.text.as_deref() == Some("Publish"))
            .expect("the display label remains");
        runner.click_xy(
            publish.rect[0] + publish.rect[2] / 2.,
            publish.rect[1] + publish.rect[3] / 2.,
        );
        assert!(
            runner.state_mut().take_workspace_events().is_empty(),
            "a raw action must not leave the phone"
        );
        assert!(runner.state_mut().take_desktop_actions().is_empty());

        open(&mut runner, route("blue"));
        assert!(visible(&runner, "Waiting for the page from your computer."));
        assert!(!visible(&runner, "Body for red"));
        let changed = subscriptions(&mut runner);
        let [WorkspaceEvent::DropViews(dropped), ask] = changed.as_slice()
        else {
            panic!("expected an unsubscribe and a subscription: {changed:?}")
        };
        assert_eq!(*dropped, red);
        let blue = requested(ask);
        assert_ne!(red, blue);
        deliver(&mut runner, &blue, "Blue items", "Body for blue", false);
        assert!(visible(&runner, "Blue items"));
        assert!(visible(&runner, "Body for blue"));

        runner.resize(450., 810.);
        assert!(visible(&runner, "Waiting for the page from your computer."));
        assert!(!visible(&runner, "Body for blue"));
        let resized = subscriptions(&mut runner);
        let [WorkspaceEvent::DropViews(dropped), ask] = resized.as_slice()
        else {
            panic!("expected a resized subscription: {resized:?}")
        };
        assert_eq!(*dropped, blue);
        let wide = requested(ask);
        assert_ne!(wide[0].layout, blue[0].layout);
        assert_eq!(wide[0].view, blue[0].view);
        runner.state_mut().apply_host_update(
            &HostUpdate::Views {
                answers: vec![(wide[0].clone(), Built::Nothing)],
            },
            1,
        );
        runner.invalidate();
        runner.settle();
        assert!(visible(&runner, "This page is unavailable on the phone."));
        assert!(subscriptions(&mut runner).is_empty());
        open(&mut runner, Route::Active);
        assert_eq!(
            subscriptions(&mut runner),
            [WorkspaceEvent::DropViews(wide)]
        );
        assert!(subscriptions(&mut runner).is_empty());

        let encoded = runner.state().with_workspace(|ws| {
            heiko_crdt::canonical::encode(&ws.persisted_replica()).unwrap()
        });
        let mut state = RuneShellState::new_workspace(390.);
        state.use_remote_legacy_pages();
        state.update_workspace(|ws| {
            (
                (),
                ws.restore_replica(
                    heiko_crdt::canonical::decode(&encoded).unwrap(),
                    1,
                ),
            )
        });
        install_plugin_body_root(&mut state);
        let mut restored = RuneScreenRunner::new(state, (390., 810.));
        open(&mut restored, route("blue"));
        assert!(visible(&restored, "Blue items"));
        assert!(visible(&restored, "Body for blue"));
        assert!(subscriptions(&mut restored).is_empty());
        restored.state_mut().set_legacy_page_connection(true);
        assert_eq!(
            subscriptions(&mut restored),
            [WorkspaceEvent::AskViews(blue)]
        );
        assert!(subscriptions(&mut restored).is_empty());

        restored.state_mut().set_legacy_page_connection(false);
        restored.state_mut().update_workspace(|ws| {
            ws.reset_replica();
            ((), Vec::new())
        });
        restored.invalidate();
        restored.settle();
        assert!(!visible(&restored, "Body for blue"));
        assert!(visible(
            &restored,
            "Waiting for the page from your computer."
        ));
    }
}
