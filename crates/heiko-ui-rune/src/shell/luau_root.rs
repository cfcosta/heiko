//! Connects a local Luau root to the native frame and navigation reducer.

use std::{
    num::NonZeroUsize,
    rc::Rc,
    sync::{Arc, Mutex},
};

use heiko_ui_client::{
    activation::{Dispatcher, Event, Source, Target},
    binding::{Handle, MountId, Owner, Registry},
};
use heiko_ui_client_luau::root::{Frame, Root};
use heiko_ui_data::theme::Palette;
use heiko_ui_state::{
    client_graph_replica::Page,
    client_navigation::{MAX_RUN_PAGE, NavigationSnapshot},
};
use heiko_ui_tree_rune::client::Draw;
use rune::{El, text};

use super::{
    ContentFrame,
    navigation::KnownPages,
    root::{ActiveRoot, Render},
};
use crate::RuneShellState;

pub(super) fn prepare(
    state: &RuneShellState,
    root: Root,
    installation: u64,
) -> Result<Render, String> {
    if !state.workspace_backed {
        return Err("a client root requires a workspace".to_owned());
    }
    let mut live = Live::new(root, installation);
    live.refresh(Input::capture(state, state.window_size))?;
    Ok(live.into_renderer())
}

pub(super) fn prepare_verified(
    state: &RuneShellState,
    verified: &heiko_ui_client::bundle::Verified,
    identity: &heiko_ui_client::ClientContribution,
    installation: u64,
) -> Result<Render, String> {
    let approval = heiko_ui_client_luau::bundle::Approval {
        package: &identity.package,
        digest: verified.digest(),
        pins: &std::collections::BTreeMap::new(),
    };
    let (declared, renderer) =
        prepare_release(state, verified, &approval, installation)?;
    if declared != *identity {
        return Err(
            "the packaged root declares a different contribution".into()
        );
    }
    Ok(renderer)
}

pub(super) fn prepare_release(
    state: &RuneShellState,
    verified: &heiko_ui_client::bundle::Verified,
    approval: &heiko_ui_client_luau::bundle::Approval<'_>,
    installation: u64,
) -> Result<(heiko_ui_client::ClientContribution, Render), String> {
    if !state.workspace_backed {
        return Err("a client root requires a workspace".to_owned());
    }
    let input = Input::capture(state, state.window_size);
    let (root, frame) = heiko_ui_client_luau::bundle::stage_root(
        verified,
        approval,
        &input.props(),
    )
    .map_err(|error| error.to_string())?;
    let identity = root.identity().clone();
    let mut live = Live::new(root, installation);
    live.install(&input, frame)?;
    live.input = Some(input);
    Ok((identity, live.into_renderer()))
}

#[derive(PartialEq)]
struct Input {
    navigation: NavigationSnapshot,
    issues_graph: Option<Page>,
    viewport: (f32, f32),
}

impl Input {
    fn capture(state: &RuneShellState, viewport: (f32, f32)) -> Self {
        let (navigation, issues_graph) = state.with_workspace(|workspace| {
            let navigation = workspace
                .client_navigation(
                    NonZeroUsize::new(MAX_RUN_PAGE).unwrap(),
                    None,
                )
                .expect("initial navigation snapshot");
            let graph = workspace.route().issues_graph().map(|address| {
                workspace.client_graph_page(
                    address.project,
                    address.epic.as_ref(),
                    state.remote_page_connection(),
                )
            });
            (navigation, graph)
        });
        let viewport = if state.phone_preview {
            (390.0, 844.0)
        } else {
            viewport
        };
        Self {
            navigation,
            issues_graph,
            viewport,
        }
    }

    fn props(&self) -> serde_json::Value {
        let (width, height) = self.viewport;
        let mut props = serde_json::json!({
            "navigation": self.navigation,
            "viewport": { "width": width, "height": height },
        });
        if let Some(graph) = &self.issues_graph {
            props["issues_graph"] = serde_json::to_value(graph)
                .expect("validated graph projection");
        }
        props
    }
}

struct Live {
    root: Root,
    installation: u64,
    input: Option<Input>,
    rendered: Option<Rendered>,
    failure: Option<String>,
    registry: Registry<Target>,
    dispatcher: Dispatcher,
}

struct Rendered {
    owner: Owner,
    mount: MountId,
    frame: Frame,
}

impl Live {
    fn new(root: Root, installation: u64) -> Self {
        Self {
            root,
            installation,
            input: None,
            rendered: None,
            failure: None,
            registry: Registry::default(),
            dispatcher: Dispatcher::default(),
        }
    }

    fn into_renderer(self) -> Render {
        let live = Arc::new(Mutex::new(self));
        Arc::new(move |state, frame| {
            let mut current = live.lock().expect("client root");
            let _ = current.refresh(Input::capture(state, frame.viewport));
            current.draw(state, frame, &live)
        })
    }

    fn refresh(&mut self, input: Input) -> Result<(), String> {
        if self.input.as_ref() == Some(&input) {
            return Ok(());
        }
        if self.input.as_ref().is_some_and(|previous| {
            previous.navigation.project != input.navigation.project
                || previous.issues_graph.as_ref().is_some_and(|old| {
                    old.projection.is_some()
                        && input.issues_graph.as_ref().is_none_or(|graph| {
                            graph.projection.is_none()
                                || !old.same_authority(graph)
                        })
                })
        }) && let Some(current) = self.rendered.take()
        {
            self.registry.unmount(current.mount);
        }
        let result = self.replace(&input);
        self.input = Some(input);
        self.failure = result.as_ref().err().cloned();
        result
    }

    fn replace(&mut self, input: &Input) -> Result<(), String> {
        let frame = self
            .root
            .render(&input.props())
            .map_err(|error| error.to_string())?;
        self.install(input, frame)
    }

    fn install(&mut self, input: &Input, frame: Frame) -> Result<(), String> {
        let project = &input.navigation.project;
        if self
            .rendered
            .as_ref()
            .is_some_and(|current| &current.owner.project != project)
        {
            let current = self.rendered.take().expect("previous root");
            self.registry.unmount(current.mount);
        }
        let identity = self.root.identity();
        let owner = Owner {
            window: self.installation,
            surface: "window-root".to_owned(),
            package: identity.package.clone(),
            contribution: identity.contribution.clone(),
            project: project.clone(),
        };
        let mount = match &self.rendered {
            Some(current) => current.mount,
            None => self
                .registry
                .mount(owner.clone())
                .map_err(|error| format!("{error:?}"))?,
        };
        self.registry
            .paint(
                mount,
                frame.targets.iter().map(|(key, effect)| {
                    (key.clone(), Target::Direct(effect.clone()))
                }),
            )
            .map_err(|error| format!("{error:?}"))?;
        self.rendered = Some(Rendered {
            owner,
            mount,
            frame,
        });
        Ok(())
    }

    fn draw(
        &self,
        state: &RuneShellState,
        frame: ContentFrame<'_>,
        live: &Arc<Mutex<Self>>,
    ) -> El {
        let Some(current) = &self.rendered else {
            return text(self.failure.clone().unwrap_or_else(|| {
                "The window root is unavailable".to_owned()
            }));
        };
        let live = Arc::downgrade(live);
        Draw {
            palette: &Palette::HEIKO,
            registry: &self.registry,
            mount: current.mount,
            bindings: &current.frame.bindings,
            on_press: Rc::new(move |state, handle| {
                if let Some(live) = live.upgrade() {
                    live.lock().expect("client root").press(state, handle);
                }
            }),
            child: &|token| {
                if current.frame.body == Some(token) {
                    frame.mount_legacy_body(state).ok()
                } else {
                    None
                }
            },
            compact: frame.layout.is_phone(),
            width: frame.viewport.0,
        }
        .render(&current.frame.plan)
        .map(|frame| frame.view.key("luau-window-root").w_full().h_full())
        .unwrap_or_else(text)
    }

    fn press(&mut self, state: &mut RuneShellState, handle: Handle) {
        if !matches!(&state.window_root, ActiveRoot::Installed { installation, .. } if *installation == self.installation)
        {
            return;
        }
        let Some(current) = &self.rendered else {
            return;
        };
        let Ok(event) = Event::capture(handle, Source::Pointer) else {
            return;
        };
        let pages = state
            .client_pages
            .iter()
            .filter_map(|(key, page)| {
                (Some(page.query().scope.project.as_str())
                    == current.owner.project.as_deref())
                .then(|| key.clone())
            })
            .collect::<KnownPages>();
        let _ = state.activate_navigation(
            &mut self.dispatcher,
            &self.registry,
            &current.owner,
            event,
            &pages,
            |_| unreachable!("root navigation uses direct bindings"),
        );
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use heiko_agent::tool::RunId;
    use heiko_ui_client::{
        ApiVersion,
        ClientContribution,
        ContributionId,
        PackageId,
    };
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        route::Route,
        update::HostUpdate,
        view::RunView,
        workspace::WorkspaceEvent,
    };
    use rune::{ElementInfo, Ime, Key, KeyEvent, Mods};

    use super::*;
    use crate::{
        RuneScreenRunner,
        ShellAction,
        shell::root::{Catalog as Roots, Choice, Error},
    };

    fn choice(package: &str) -> Choice {
        Choice::Installed(identity(package))
    }

    fn identity(package: &str) -> ClientContribution {
        ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new(package),
            contribution: ContributionId::new("window"),
        }
    }

    fn package(roots: &mut Roots, name: &str, api: u32, order: &str) {
        let source = format!(
            r#"
local ui = require("heiko").ui
return ui.root {{ id = "window", render = function(view, nav, body)
    assert(view.viewport.width >= 390 and view.viewport.height > 0)
    local controls = {{ ui.button("Layout back", nav.back()) }}
    for _, project in ipairs(view.navigation.projects) do
        table.insert(controls, ui.button(project.name, nav.project(project.id)))
    end
    for _, run in ipairs(view.navigation.runs) do
        table.insert(controls, ui.button(run.title, nav.run(run.id)))
    end
    local bar = ui.row(controls)
    return ui.stack({{{order}}})
end }}
"#
        );
        roots
            .register_luau(
                identity(name),
                api,
                BTreeMap::from([("client".to_owned(), source)]),
                "client".to_owned(),
            )
            .unwrap();
    }

    fn workspace(width: f32) -> RuneShellState {
        let mut state = RuneShellState::new_workspace(width);
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(Catalog {
                projects: vec![
                    Project::new("work", "Work layout", []),
                    Project::new("home", "Home layout", []),
                ],
                ..Default::default()
            })),
            0,
        );
        for (id, title, project) in [
            ("run-a", "Open alpha", "work"),
            ("run-b", "Open beta", "home"),
        ] {
            state.apply_host_update(
                &HostUpdate::Run(Box::new(
                    RunView::new(RunId(id.into()), title, "coder", "model")
                        .in_project(project, project),
                )),
                0,
            );
        }
        state.select_workspace_project(&"work".into());
        state.navigate_workspace(Route::inbox());
        state.take_workspace_events();
        state
    }

    fn button(runner: &RuneScreenRunner, label: &str) -> ElementInfo {
        let mut controls = runner.elements().into_iter().filter(|element| {
            !element.exiting
                && element.role == "button"
                && element.label.as_deref() == Some(label)
                && element
                    .key
                    .as_ref()
                    .is_some_and(|key| key.starts_with("client-"))
        });
        let control = controls
            .next()
            .unwrap_or_else(|| panic!("missing {label:?}"));
        assert!(controls.next().is_none(), "duplicate button {label:?}");
        control
    }

    fn click(runner: &mut RuneScreenRunner, label: &str) {
        let [x, y, w, h] = button(runner, label).rect;
        assert!(
            x >= 0.0 && y >= 0.0 && w > 0.0 && h > 0.0,
            "{label}: {:?}",
            [x, y, w, h]
        );
        assert!(
            x + w / 2.0 < runner.viewport().0
                && y + h / 2.0 < runner.viewport().1
        );
        runner.click_xy(x + w / 2.0, y + h / 2.0);
    }

    fn route(state: &RuneShellState) -> Route {
        state.with_workspace(|workspace| workspace.route().clone())
    }

    fn events(
        runner: &mut RuneScreenRunner,
        state: &mut RuneShellState,
    ) -> Vec<WorkspaceEvent> {
        assert_eq!(route(runner.state()), route(state));
        let actual = runner.state_mut().take_workspace_events();
        assert_eq!(actual, state.take_workspace_events());
        actual
    }

    #[test]
    fn client_first_root_real_navigation_at_every_breakpoint() {
        let mut roots = Roots::default();
        package(&mut roots, "above", 1, "bar, body");
        package(&mut roots, "below", 1, "body, bar");
        for width in [390.0, 719.0, 720.0, 960.0, 1099.0, 1100.0, 1440.0] {
            let mut results = Vec::new();
            for (first, second) in [("above", "below"), ("below", "above")] {
                let viewport = (width, 900.0);
                let mut native = workspace(width);
                let mut runner = RuneScreenRunner::with_root(
                    workspace(width),
                    viewport,
                    &roots,
                    &choice(first),
                )
                .unwrap();
                assert_eq!(runner.root(), choice(first));
                let position = button(&runner, "Layout back").rect[1];
                click(&mut runner, "Open alpha");
                native.navigate_workspace(Route::Run(RunId("run-a".into())));
                let open_first = events(&mut runner, &mut native).len();
                click(&mut runner, "Layout back");
                native.apply(ShellAction::GoBack);
                let back = events(&mut runner, &mut native).len();
                click(&mut runner, "Home layout");
                native.apply(ShellAction::SelectProject("home".to_owned()));
                assert_eq!(
                    runner.state().with_workspace(
                        |workspace| workspace.active_project_id()
                    ),
                    Some("home".into())
                );
                let project = events(&mut runner, &mut native).len();
                runner.choose_root(&roots, &choice(second)).unwrap();
                assert_eq!(runner.root(), choice(second));
                assert!(events(&mut runner, &mut native).is_empty());
                let new_position = button(&runner, "Layout back").rect[1];
                assert!(
                    (new_position - position).abs() > 100.0,
                    "{width} {first} {position} {new_position}"
                );
                click(&mut runner, "Open beta");
                native.navigate_workspace(Route::Run(RunId("run-b".into())));
                let open_second = events(&mut runner, &mut native).len();
                results.push((open_first, back, project, open_second));
            }
            assert_eq!(results[0], results[1]);
        }
    }

    #[test]
    fn client_first_root_rejects_invalid_candidates_and_keeps_native_edit_focus()
     {
        let mut roots = Roots::default();
        package(&mut roots, "above", 1, "bar, body");
        package(&mut roots, "below", 1, "body, bar");
        package(&mut roots, "wrong-api", 2, "bar, body");
        package(&mut roots, "duplicate", 1, "bar, body, body");
        let viewport = (1440.0, 900.0);
        let mut runner = RuneScreenRunner::with_root(
            workspace(viewport.0),
            viewport,
            &roots,
            &choice("above"),
        )
        .unwrap();
        assert_eq!(
            RuneScreenRunner::new(workspace(viewport.0), viewport).root(),
            Choice::Bundled
        );
        for (name, expected) in [
            ("wrong-api", "unsupported client API"),
            ("duplicate", "used twice"),
        ] {
            let error = runner.choose_root(&roots, &choice(name)).unwrap_err();
            assert!(
                matches!(error, Error::Invalid { message, .. } if message.contains(expected)),
                "{name}"
            );
            assert_eq!(runner.root(), choice("above"));
        }
        click(&mut runner, "Open alpha");
        runner.click("composer-input").unwrap();
        runner.send_key(KeyEvent {
            key: Key::Text("ab".to_owned()),
            mods: Mods::default(),
        });
        runner.ime(Ime::Preedit("にほ".into(), Some((6, 6)), Vec::new()));
        assert!(runner.state().composer.is_composing());
        assert_eq!(runner.state().composer_text(), "ab");
        let position = button(&runner, "Layout back").rect[1];
        runner.state_mut().take_workspace_events();
        runner.choose_root(&roots, &choice("below")).unwrap();
        assert_ne!(position, button(&runner, "Layout back").rect[1]);
        assert!(runner.state_mut().take_workspace_events().is_empty());
        assert!(runner.elements().iter().any(|element| {
            element.key.as_deref() == Some("composer-input") && element.focused
        }));
        runner.ime(Ime::Commit("日本".into()));
        assert_eq!(runner.state().composer_text(), "ab日本");
        assert_eq!(route(runner.state()), Route::Run(RunId("run-a".into())));
    }

    #[test]
    fn client_release_activate_expires_an_already_captured_click() {
        use heiko_ui_client_luau::Program;

        let mut state = workspace(390.0);
        let id = identity("downloaded");
        let program = Program::v1(
            id.package.clone(),
            BTreeMap::from([(
                "client".to_owned(),
                r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, nav)
    return ui.button("Open alpha", nav.run("run-a"))
end }
"#
                .to_owned(),
            )]),
        );
        let mut old =
            Live::new(Root::load(program, "client".into()).unwrap(), 9001);
        old.refresh(Input::capture(&state, (390.0, 844.0))).unwrap();
        let rendered = old.rendered.as_ref().unwrap();
        assert_eq!(rendered.frame.bindings.len(), 1);
        let key = rendered.frame.bindings.values().next().unwrap();
        let captured = old.registry.handle(rendered.mount, key).unwrap();
        state.window_root = ActiveRoot::Installed {
            id,
            digest: None,
            render: Arc::new(|_, _| rune::text("Previous root")),
            shortcuts: None,
            installation: old.installation,
        };
        old.press(&mut state, captured);
        assert_eq!(route(&state), Route::Run(RunId("run-a".into())));
        state.navigate_workspace(Route::inbox());
        state.take_workspace_events();

        let mut next = Roots::default();
        package(&mut next, "next", 1, "bar, body");
        state.choose_root(&next, &choice("next")).unwrap();
        old.press(&mut state, captured);
        assert_eq!(route(&state), Route::inbox());
        assert!(state.take_workspace_events().is_empty());
    }
}
