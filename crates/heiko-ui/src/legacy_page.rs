//! Approved legacy page rendering for paired phones.

use std::{cell::Cell, collections::BTreeMap, rc::Rc};

use heiko_ui_plugin::{
    Env,
    Handle,
    PluginValue,
    wire::{Built, View, ViewKey},
};
use heiko_ui_state::{plugins::registry, workspace::Synced};

pub(crate) fn build(synced: &Synced, key: &ViewKey) -> Built {
    build_with(synced, key, heiko_ui_plugin::tree::Node::into_read_only)
}

/// Captures an approved page before its host-only controls are projected.
pub(crate) fn build_unprojected(synced: &Synced, key: &ViewKey) -> Built {
    build_with(synced, key, |node| node)
}

fn build_with(
    synced: &Synced,
    key: &ViewKey,
    project: impl FnOnce(heiko_ui_plugin::tree::Node) -> heiko_ui_plugin::tree::Node,
) -> Built {
    let (name, page, params) = match &key.view {
        View::Page {
            plugin,
            page,
            params,
        }
        | View::Title {
            plugin,
            page,
            params,
        } => (plugin, page, params),
        _ => return Built::Nothing,
    };
    let Some(plugin) = registry().get(name) else {
        return Built::Nothing;
    };
    if !plugin.allows_phone_page(page, params) {
        return Built::Nothing;
    }

    let no_data = PluginValue::default();
    let no_settings = PluginValue::default();
    let catalog = &synced.catalog;
    let data = catalog.plugin_data.get(name).unwrap_or(&no_data);
    let projects = catalog
        .projects
        .iter()
        .filter(|project| !project.hidden)
        .filter_map(|project| {
            Some((project.id.0.clone(), project.plugins.get(name)?))
        })
        .collect();
    // Give an approved renderer its replicated data and visible projects.
    // Credentials, drafts, and other plugins' data are outside this context.
    let requested_effect = Rc::new(Cell::new(false));
    let attempted = Rc::clone(&requested_effect);
    let env = Env {
        state: None,
        data,
        settings: &no_settings,
        projects: &projects,
        run: None,
        params,
        compact: key.layout.compact,
        width: key.layout.width(),
        handle: Handle::new(
            plugin.name(),
            Rc::new(move |_, _| attempted.set(true)),
        ),
        runs: &|| Vec::new(),
        cards: &|_| Vec::new(),
        others: &BTreeMap::new(),
        ui_state: &BTreeMap::new(),
        transient_ui: &BTreeMap::new(),
    };
    let built = match &key.view {
        View::Page { .. } => {
            plugin
                .draw_page(page, env)
                .map(|(tree, framed)| Built::Page {
                    tree: project(tree),
                    framed,
                })
        }
        View::Title { .. } => plugin
            .page_title(page, env)
            .map(|title| Built::Title { title }),
        _ => None,
    };
    if requested_effect.get() {
        return Built::Nothing;
    }
    built.unwrap_or(Built::Nothing)
}

#[cfg(test)]
mod tests {
    use std::{
        process::Command,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use heiko_ui_plugin::{
        Declaration,
        Manifest,
        Page,
        Registry,
        UiPlugin,
        tree::{ButtonSize, Kind, Node},
        wire::{AtKey, Layout},
    };
    use heiko_ui_state::{
        class_a::ClassAState,
        plugins::{install, installed},
        workspace::WorkspaceEvent,
    };
    use serde_json::json;

    use super::*;
    use crate::{
        mirror::{MirrorReactor, MirrorTarget},
        phones::PhoneUp,
        update::HostUpdate,
    };

    static DRAWS: AtomicUsize = AtomicUsize::new(0);

    struct Fixture(&'static str);

    impl UiPlugin for Fixture {
        type State = ();
        type Data = String;
        type ProjectData = ();
        type Settings = ();

        fn name(&self) -> &'static str {
            self.0
        }

        fn declaration(&self) -> Declaration {
            if self.0 == "private-fixture" {
                Declaration::new().computer_only()
            } else {
                Declaration::new()
            }
        }

        fn manifest(&self) -> Manifest<Self> {
            Manifest::new().page(
                Page::new(
                    "items",
                    |view: &mut heiko_ui_plugin::ViewCx<'_, Self>| {
                        DRAWS.fetch_add(1, Ordering::Relaxed);
                        if view.params.contains_key("effect") {
                            view.handle.note("suppressed render effect");
                        }
                        Node::Stack {
                            children: vec![
                                Node::Text {
                                    text: format!(
                                        "body/{}/{}/{}/{}",
                                        view.data,
                                        view.params["filter"],
                                        view.compact,
                                        view.width
                                    ),
                                },
                                Node::Button {
                                    label: "Change item".into(),
                                    action: "mutate".into(),
                                    args: json!({"private": "payload-canary"}),
                                    kind: Kind::Plain,
                                    icon: None,
                                    size: ButtonSize::default(),
                                    wide: false,
                                },
                            ],
                        }
                    },
                )
                .title(|view| {
                    format!("{} / {}", view.data, view.params["filter"])
                })
                .phone_read(|params| {
                    params.contains_key("filter")
                        && !params.contains_key("private")
                })
                .framed(),
            )
        }
    }

    #[derive(Default)]
    struct Target(Synced);

    impl MirrorTarget for Target {
        fn synced(&self) -> &Synced {
            &self.0
        }

        fn apply_class_a(&mut self, _: Box<ClassAState>) {
            panic!("asking for views must be read-only");
        }
    }

    fn key(plugin: &str, filter: &str, compact: bool, width: f32) -> ViewKey {
        ViewKey {
            layout: Layout::of(compact, width),
            view: View::Page {
                plugin: plugin.into(),
                page: "items".into(),
                params: [("filter".into(), filter.into())].into(),
            },
        }
    }

    fn title_key(key: &ViewKey) -> ViewKey {
        let View::Page {
            plugin,
            page,
            params,
        } = &key.view
        else {
            panic!("expected page")
        };
        ViewKey {
            layout: key.layout,
            view: View::Title {
                plugin: plugin.clone(),
                page: page.clone(),
                params: params.clone(),
            },
        }
    }

    fn answers(
        feed: &heiko_ui_plugin::app::Feed,
        device: &str,
    ) -> Vec<(ViewKey, Built)> {
        assert_eq!(feed.target.as_deref(), Some(device));
        assert!(feed.transient);
        let update: HostUpdate =
            heiko_crdt::canonical::decode(&feed.body).unwrap();
        let HostUpdate::Views { answers } = update else {
            panic!("expected view answers")
        };
        answers
    }

    fn ask(
        reactor: &mut MirrorReactor,
        target: &mut Target,
        device: &str,
        keys: Vec<ViewKey>,
    ) -> Vec<(ViewKey, Built)> {
        let step = reactor.handle_phone_up(
            device,
            PhoneUp::Event(WorkspaceEvent::AskViews(keys)),
            None,
            target,
        );
        assert!(step.events.is_empty());
        assert_eq!(step.feeds.len(), 1);
        answers(&step.feeds[0], device)
    }

    fn body(built: &Built) -> String {
        let Built::Page {
            tree: Node::Stack { children },
            framed: true,
        } = built
        else {
            panic!("expected framed page, got {built:?}")
        };
        let [Node::Text { text }, Node::Toned { text: label, .. }] =
            children.as_slice()
        else {
            panic!(
                "expected display text and an inert control, got {children:?}"
            )
        };
        assert_eq!(label, "Change item");
        text.clone()
    }

    #[test]
    fn client_legacy_page_builder_scopes_and_refreshes_real_view_requests() {
        const CHILD: &str = "HEIKO_LEGACY_PAGE_BUILDER_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "legacy_page::tests::client_legacy_page_builder_scopes_and_refreshes_real_view_requests", "--nocapture"])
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
        assert!(!installed());
        let agents = heiko_agents::AgentsUi;
        let agents_name = agents.name();
        assert!(!agents.declaration().reach.computer_only);
        install(
            Registry::new()
                .with(Fixture("fixture"))
                .with(Fixture("private-fixture"))
                .with(agents),
        );
        let mut reactor = MirrorReactor::new();
        reactor.set_mirrored(true);
        let mut target = Target::default();
        target
            .0
            .catalog
            .plugin_data
            .insert("fixture".into(), PluginValue::typed("before".to_owned()));

        let red = key("fixture", "red", true, 380.);
        let blue = key("fixture", "blue", true, 380.);
        let wide = key("fixture", "red", false, 740.);
        let title = title_key(&red);
        let initial = ask(
            &mut reactor,
            &mut target,
            "phone-a",
            vec![red.clone(), title.clone(), blue.clone(), wide.clone()],
        );
        assert_eq!(initial.len(), 4);
        assert_eq!(initial[0].0, red);
        assert_eq!(body(&initial[0].1), "body/before/red/true/400");
        assert_eq!(
            initial[1],
            (
                title.clone(),
                Built::Title {
                    title: "before / red".into()
                }
            )
        );
        assert_eq!(initial[2].0, blue);
        assert_eq!(body(&initial[2].1), "body/before/blue/true/400");
        assert_eq!(initial[3].0, wide);
        assert_eq!(body(&initial[3].1), "body/before/red/false/760");

        let unapproved = ViewKey {
            view: View::Page {
                plugin: "fixture".into(),
                page: "items".into(),
                params: [
                    ("filter".into(), "red".into()),
                    ("private".into(), "1".into()),
                ]
                .into(),
            },
            layout: red.layout,
        };
        let point = ViewKey {
            view: View::Point {
                point: "page".into(),
                at: AtKey::App,
            },
            layout: red.layout,
        };
        let denied = vec![
            key("missing", "red", true, 380.),
            key("private-fixture", "red", true, 380.),
            unapproved,
            point,
        ];
        let before = DRAWS.load(Ordering::Relaxed);
        assert_eq!(
            ask(&mut reactor, &mut target, "phone-b", denied.clone()),
            denied
                .into_iter()
                .map(|key| (key, Built::Nothing))
                .collect::<Vec<_>>()
        );
        assert_eq!(DRAWS.load(Ordering::Relaxed), before);
        let effect = ViewKey {
            view: View::Page {
                plugin: "fixture".into(),
                page: "items".into(),
                params: [
                    ("filter".into(), "red".into()),
                    ("effect".into(), "1".into()),
                ]
                .into(),
            },
            layout: red.layout,
        };
        assert_eq!(
            ask(&mut reactor, &mut target, "phone-b", vec![effect.clone()]),
            vec![(effect.clone(), Built::Nothing)]
        );
        assert_eq!(DRAWS.load(Ordering::Relaxed), before + 1);

        let agents = ViewKey {
            view: View::Page {
                plugin: agents_name.into(),
                page: "agents".into(),
                params: BTreeMap::new(),
            },
            layout: red.layout,
        };
        let agents_title = title_key(&agents);
        let built_in = ask(
            &mut reactor,
            &mut target,
            "phone-b",
            vec![agents.clone(), agents_title.clone()],
        );
        assert_eq!(built_in[0].0, agents);
        assert!(
            matches!(&built_in[0].1, Built::Page { framed: true, tree } if serde_json::to_string(tree).unwrap().contains("No agents yet."))
        );
        assert_eq!(
            built_in[1],
            (
                agents_title,
                Built::Title {
                    title: "Agents".into()
                }
            )
        );
        let private_agents = ViewKey {
            view: View::Page {
                plugin: agents_name.into(),
                page: "agents".into(),
                params: [("section".into(), "keys".into())].into(),
            },
            layout: red.layout,
        };
        assert_eq!(
            ask(
                &mut reactor,
                &mut target,
                "phone-b",
                vec![private_agents.clone()]
            ),
            vec![(private_agents.clone(), Built::Nothing)]
        );
        ask(&mut reactor, &mut target, "phone-b", vec![red.clone()]);
        reactor.handle_phone_up(
            "phone-a",
            PhoneUp::Event(WorkspaceEvent::DropViews(vec![
                blue.clone(),
                wide.clone(),
            ])),
            None,
            &mut target,
        );
        reactor.handle_phone_up(
            "phone-b",
            PhoneUp::Event(WorkspaceEvent::DropViews(vec![
                red.clone(),
                effect,
            ])),
            None,
            &mut target,
        );
        assert!(!reactor.phones().subscribers().contains_key(&blue));
        assert!(!reactor.phones().subscribers().contains_key(&wide));
        assert!(!reactor.phones().views_for("phone-b").contains_key(&red));

        let mut updated = target.0.catalog.clone();
        updated
            .plugin_data
            .insert("fixture".into(), PluginValue::typed("after".to_owned()));
        let update = HostUpdate::catalog(updated);
        let mut flows = Default::default();
        let mut hlc = heiko_crdt::dot::HlcClock::new(
            heiko_crdt::dot::ReplicaId::from_bytes([1; 16]),
        );
        let (feeds, _) = reactor.apply_update(
            &mut target.0,
            &mut flows,
            &mut hlc,
            1,
            &update,
        );
        let targeted: Vec<_> =
            feeds.iter().filter(|feed| feed.target.is_some()).collect();
        assert_eq!(targeted.len(), 1);
        let refreshed: BTreeMap<_, _> =
            answers(targeted[0], "phone-a").into_iter().collect();
        assert_eq!(refreshed.len(), 2);
        assert_eq!(body(&refreshed[&red]), "body/after/red/true/400");
        assert_eq!(
            refreshed[&title],
            Built::Title {
                title: "after / red".into()
            }
        );
        reactor.handle_phone_up(
            "phone-a",
            PhoneUp::Event(WorkspaceEvent::DropViews(vec![red.clone(), title])),
            None,
            &mut target,
        );
        assert!(reactor.phones().views_for("phone-a").is_empty());
        assert!(!reactor.phones().subscribers().contains_key(&red));
    }
}
