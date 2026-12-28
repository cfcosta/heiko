use std::process::Command;

use heiko_ui_kit_rune::assets::Icon;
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

use super::RuneShellState;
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

fn install_default_root(state: &mut RuneShellState) {
    let src_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../client/default/src");
    let mut modules = std::collections::BTreeMap::new();
    for entry in std::fs::read_dir(&src_dir).expect("read default root src") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("luau") {
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .expect("module stem")
                .to_owned();
            let source =
                std::fs::read_to_string(&path).expect("read default module");
            modules.insert(name, source);
        }
    }
    let root = heiko_ui_client_luau::root::Root::load(
        heiko_ui_client_luau::Program::v1(
            heiko_ui_client::PackageId::new("heiko-default-root"),
            modules,
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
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
    let mut state = RuneShellState::new_workspace(1440.);
    install_default_root(&mut state);
    let mut runner = RuneScreenRunner::new(state, (1440., 900.));
    runner.open(Route::inbox());
    let search_key = runner
        .elements()
        .into_iter()
        .find(|element| {
            !element.exiting
                && element.role == "button"
                && element.label.as_deref() == Some("Search")
        })
        .and_then(|element| element.key)
        .expect("search button in bundled default root");
    runner.click(&search_key).unwrap();
    runner.ime(rune::Ime::Commit("Synthetic inventory".into()));
    let key = runner
        .elements()
        .into_iter()
        .find(|element| {
            !element.exiting
                && element.role == "button"
                && element.label.as_deref()
                    == Some("Synthetic inventory result")
        })
        .and_then(|element| element.key)
        .unwrap_or_else(|| {
            panic!(
                "{}: search palette never rendered the registered result",
                SEARCH.name,
            )
        });
    runner.click(&key).unwrap();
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
