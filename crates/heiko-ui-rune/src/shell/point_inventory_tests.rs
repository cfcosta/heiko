use std::process::Command;

use heiko_ui_plugin::{
    Declaration,
    Link,
    Manifest,
    Page,
    Registry,
    UiPlugin,
    points::SEARCH,
    tree::Node,
    view::NavEntry,
};
use heiko_ui_state::{plugins, route::Route};

use super::{Icon, RuneShellState, ShellRoute};
use crate::RuneScreenRunner;

struct SearchProvider;

impl UiPlugin for SearchProvider {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "inventory-search"
    }

    fn declaration(&self) -> Declaration {
        Declaration::default()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .contribute(SEARCH, |_, _| {
                Some(NavEntry::new(
                    "Synthetic inventory result",
                    Icon::Search,
                    Link::page("result"),
                ))
            })
            .page(Page::new("result", |_| Node::text("Search provider body")))
    }
}

#[test]
fn client_point_inventory_search_consumer_makes_native_provider_reachable() {
    const CHILD: &str = "HEIKO_INVENTORY_SEARCH_CHILD";
    const TEST: &str = "shell::point_inventory_tests::client_point_inventory_search_consumer_makes_native_provider_reachable";
    if std::env::var_os(CHILD).is_none() {
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            out.status.success()
                && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        return;
    }

    assert_eq!(
        plugins::registry().plugins_for_point(SEARCH.name).count(),
        0
    );
    plugins::install_if_unset(|| Registry::new().with(SearchProvider));
    let mut runner = RuneScreenRunner::new(
        RuneShellState::new_workspace(1440.),
        (1440., 900.),
    );
    runner.open(ShellRoute::Inbox);
    runner.click("btn-search").unwrap();
    runner.ime(rune::Ime::Commit("Synthetic inventory".into()));
    let key = "search-plugin-inventory-search-0";
    assert!(
        runner.elements().iter().any(|element| {
            element.key.as_deref() == Some(key) && !element.exiting
        }),
        "{}: search palette never rendered the registered result",
        SEARCH.name,
    );
    runner.click(key).unwrap();
    assert_eq!(
        runner
            .state()
            .with_workspace(|workspace| workspace.route().clone()),
        Route::Plugin {
            plugin: "inventory-search".to_owned(),
            page: "result".to_owned(),
            params: Default::default(),
        }
    );
    assert!(runner.elements().iter().any(|element| {
        element.text.as_deref() == Some("Search provider body")
            && !element.exiting
    }));
}
