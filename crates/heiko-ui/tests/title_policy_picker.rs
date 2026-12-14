use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    time::Duration,
};

use heiko_crdt::dot::ReplicaId;
use heiko_luau_plugins::{LuauPluginsUi, NAME, Standing};
use heiko_luau_plugins_host::{
    LuauPluginsHost,
    client_bundle::{pack_from_directory, standalone_contracts},
    runtime::{Files, Manifest, PLUGIN},
};
use heiko_ui::host::Host;
use heiko_ui_client::bundle::Verified;
use heiko_ui_plugin::{
    Registry,
    sub_agent_policy::SUB_AGENT_POLICY,
    title::{LUAU_TITLE_POLICY, TITLE, TitlePolicy},
    vcs::VCS,
};
use heiko_ui_rune::{RuneScreenRunner, RuneShellState};
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use heiko_vcs::{CheckoutRepo, Identity, VcsHost, ui::VcsUi};
use serde_json::{Value, json};

const TEST: &str =
    "title_policy_picker::title_policy_picker_persists_a_real_click";

fn default_root() -> &'static Verified {
    static ROOT: OnceLock<Verified> = OnceLock::new();
    ROOT.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../client/default");
        let files = Files::read(&dir, PLUGIN).unwrap();
        let contracts = standalone_contracts(&files).unwrap();
        let bundle =
            pack_from_directory(&dir, &files, &contracts, &[]).unwrap();
        Verified::verify(&bundle.bytes, &bundle.digest).unwrap()
    })
}

fn overview(host: &Host) -> heiko_luau_plugins::Overview {
    let catalog = host.block_on(host.catalog());
    serde_json::from_value(catalog.plugin_data[NAME].json().clone()).unwrap()
}

fn policy(host: &Host) -> TitlePolicy {
    overview(host).title_policy.unwrap()
}

fn wait_for_checkout(host: &Host) {
    for _ in 0..150 {
        if overview(host)
            .plugins
            .iter()
            .any(|entry| entry.name == "beta")
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("test title policies were not loaded");
}

fn act(host: &Host, action: Value) -> anyhow::Result<Option<Value>> {
    host.block_on(host.plugin_act(NAME, action))
}

fn title(host: &Host) -> Option<String> {
    let title = host.slots().lock().unwrap().get(&TITLE).unwrap();
    host.block_on(title.write("task", "fixture")).unwrap()
}

fn open_picker(host: &Host) -> RuneScreenRunner {
    let mut workspace = HeadlessWorkspace::new(ReplicaId::from_bytes([3; 16]));
    workspace.apply(
        &HostUpdate::Catalog(Box::new(host.block_on(host.catalog()))),
        1,
    );
    workspace.navigate(Route::Plugins);
    let mut state = RuneShellState::from_workspace(workspace, 1440.0);
    state.install_default_luau_root(default_root()).unwrap();
    RuneScreenRunner::new(state, (1440.0, 900.0))
}

fn click(host: &Host, label: &str, expected: Value) -> Value {
    let mut app = open_picker(host);
    let button = app
        .elements()
        .into_iter()
        .find(|el| {
            !el.exiting
                && el.role == "button"
                && el.label.as_deref() == Some(label)
        })
        .unwrap_or_else(|| {
            panic!("missing button {label:?} in Plugins directory")
        });
    app.click(button.key.as_deref().unwrap()).unwrap();
    let events = app.state_mut().take_workspace_events();
    let [WorkspaceEvent::PluginAct { plugin, action, .. }] = events.as_slice()
    else {
        panic!("unexpected events from the Plugins directory: {events:?}");
    };
    assert_eq!(plugin, NAME);
    assert_eq!(action, &expected);
    action.clone()
}

fn exercise(dir: &Path) {
    heiko_ui_state::plugins::install(
        Registry::new()
            .with(heiko_store_sqlite::SqliteUi)
            .with(VcsUi)
            .with(LuauPluginsUi)
            .host(heiko_store_sqlite::SqliteHost)
            .host(VcsHost)
            .host(LuauPluginsHost),
    );
    let files = ["alpha", "beta"]
        .into_iter()
        .flat_map(|name| {
            [
                (
                    format!("{name}/heiko.toml"),
                    Manifest::text(name, "Title policy"),
                ),
                (
                    format!("{name}/src/plugin.luau"),
                    format!(
                        r#"return require("heiko").plugin {{
                fills = {{ "heiko.title", "heiko.sub-agent-policy" }},
                title = function(run) return "{name}: " .. run.task end,
                sub_agent_policy = {{ max_running = 2 }},
            }}"#
                    ),
                ),
            ]
        })
        .collect::<Vec<_>>();
    CheckoutRepo::init(&dir.join("luau-plugins"), Identity::default(), &files)
        .unwrap();

    let (host, _) =
        Host::new(crate::common::host_config(dir, None, None)).unwrap();
    wait_for_checkout(&host);
    let pending = overview(&host);
    for name in ["beta", "alpha"] {
        let entry = pending
            .plugins
            .iter()
            .find(|entry| entry.name == name)
            .unwrap();
        let Standing::Waiting { grown } = &entry.standing else {
            panic!("the host should wait before approving {entry:?}");
        };
        let digest = entry.approval_digest.as_deref().unwrap_or("");
        act(
            &host,
            json!({
                "act": "allow",
                "plugin": name,
                "digest": digest,
                "grown": grown,
            }),
        )
        .unwrap();
    }
    let initial = policy(&host);
    assert_eq!(initial.candidates, ["alpha", "beta"]);
    assert_eq!(initial.preferred, None);
    let default = title(&host).unwrap();
    assert_eq!(default, "alpha: task");
    let unaffected = {
        let slots = host.slots();
        let slots = slots.lock().unwrap();
        (
            slots.filler(VCS.name()),
            slots.get(&SUB_AGENT_POLICY).unwrap().config(),
        )
    };
    let choose_beta = click(
        &host,
        "beta",
        json!({
            "act": "set_title_policy", "choice": { "kind": "select", "package": "beta" }
        }),
    );
    act(
        &host,
        json!({ "act": "set_enabled", "plugin": "beta", "enabled": false }),
    )
    .unwrap();
    let stale = act(&host, choose_beta.clone()).unwrap_err();
    assert!(stale.to_string().contains("is unavailable"), "{stale:#}");
    assert_eq!(title(&host).as_deref(), Some(default.as_str()));
    assert!(
        !host
            .model_settings()
            .plugins
            .contains_key(LUAU_TITLE_POLICY)
    );

    act(
        &host,
        json!({ "act": "set_enabled", "plugin": "beta", "enabled": true }),
    )
    .unwrap();
    assert_eq!(policy(&host), initial);
    let path = crate::common::host_config(dir, None, None).settings;
    std::fs::create_dir(&path).unwrap();
    assert!(act(&host, choose_beta.clone()).is_err());
    assert_eq!(policy(&host), initial);
    assert_eq!(title(&host).as_deref(), Some(default.as_str()));
    std::fs::remove_dir(path).unwrap();
    assert!(
        host.block_on(host.save_plugin_settings(
            LUAU_TITLE_POLICY,
            None,
            Some(json!("beta"))
        ))
        .is_err()
    );

    act(&host, choose_beta).unwrap();
    assert_eq!(title(&host).as_deref(), Some("beta: task"));
    assert_eq!(policy(&host).candidates, initial.candidates);
    drop(host);

    let (host, _) =
        Host::new(crate::common::host_config(dir, None, None)).unwrap();
    wait_for_checkout(&host);
    assert_eq!(title(&host).as_deref(), Some("beta: task"));
    assert_eq!(policy(&host).candidates, initial.candidates);
    {
        let slots = host.slots();
        let slots = slots.lock().unwrap();
        assert_eq!(
            (
                slots.filler(VCS.name()),
                slots.get(&SUB_AGENT_POLICY).unwrap().config()
            ),
            unaffected
        );
    }
    let reset = click(
        &host,
        "Reset to default",
        json!({
            "act": "set_title_policy", "choice": { "kind": "reset" }
        }),
    );
    act(&host, reset).unwrap();
    assert_eq!(policy(&host), initial);
    assert_eq!(title(&host).as_deref(), Some(default.as_str()));
}

#[test]
fn title_policy_picker_persists_a_real_click() {
    const ROOT: &str = "HEIKO_TITLE_PICKER_TEST_ROOT";
    if let Some(root) = std::env::var_os(ROOT) {
        exercise(Path::new(&root));
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let shipped = dir.path().join("shipped");
    std::fs::create_dir(&shipped).unwrap();
    std::fs::write(
        shipped.join("built-in.toml"),
        "plugins = []\nlibraries = [\"heiko-std\"]\n",
    )
    .unwrap();
    let std = heiko_luau_plugins::packages::find()
        .unwrap()
        .join("heiko-std");
    let std_dest = shipped.join("heiko-std");
    std::fs::create_dir_all(std_dest.join("src")).unwrap();
    std::fs::copy(std.join("heiko.toml"), std_dest.join("heiko.toml")).unwrap();
    for file in std::fs::read_dir(std.join("src")).unwrap() {
        let file = file.unwrap();
        if file.file_type().unwrap().is_file() {
            std::fs::copy(
                file.path(),
                std_dest.join("src").join(file.file_name()),
            )
            .unwrap();
        }
    }
    for example in heiko_luau_plugins_host::skill::examples().unwrap() {
        for (relative, content) in example.files {
            let path =
                shipped.join("examples").join(&example.name).join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
    }
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TEST, "--nocapture"])
        .env(ROOT, dir.path())
        .env("HEIKO_PLUGINS_DIR", shipped)
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr),
    );
}
