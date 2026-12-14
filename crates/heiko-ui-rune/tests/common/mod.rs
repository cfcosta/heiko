#![allow(dead_code)]

use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::{Arc, OnceLock},
};

use heiko_agent::tool::RunId;
use heiko_crdt::dot::ReplicaId;
use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
};
use heiko_ui_client_luau::{Program, root::Root};
use heiko_ui_plugin::{ProjectId, RepoId};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    shell::root::Catalog as Roots,
};
use heiko_ui_state::{
    catalog::{Catalog, Project, Repo},
    route::Route,
    update::HostUpdate,
    view::{Item, RunStatus, RunView},
    workspace::headless::HeadlessWorkspace,
};
use rune::{Key, KeyEvent, Mods, Runtime};

pub const DESKTOP: (f32, f32) = (1440.0, 900.0);
pub const PHONE: (f32, f32) = (390.0, 844.0);

pub fn key(key: Key) -> KeyEvent {
    KeyEvent {
        key,
        mods: Mods::default(),
    }
}

pub fn key_char(ch: char) -> KeyEvent {
    key(Key::Text(ch.to_string()))
}

pub fn key_backspace() -> KeyEvent {
    key(Key::Backspace)
}

pub fn cmd_key(ch: char) -> KeyEvent {
    KeyEvent {
        key: Key::Command(ch),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    }
}

pub fn ctrl_key(ch: char) -> KeyEvent {
    KeyEvent {
        key: Key::Command(ch),
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    }
}

pub fn type_str(runner: &mut RuneScreenRunner, text: &str) {
    for ch in text.chars() {
        runner.send_key(key_char(ch));
    }
}

pub fn route(runner: &RuneScreenRunner) -> Route {
    runner.state().with_workspace(|ws| ws.route().clone())
}

pub fn box_ids(runner: &RuneScreenRunner) -> Vec<String> {
    runner.probed_boxes().into_iter().map(|b| b.id).collect()
}

pub fn has_box(runner: &RuneScreenRunner, id: &str) -> bool {
    runner.probed_boxes().iter().any(|b| b.id == id)
}

pub fn has_key(runner: &RuneScreenRunner, key: &str) -> bool {
    runner
        .elements()
        .iter()
        .any(|el| el.key.as_deref() == Some(key))
}

pub fn text_of(runner: &RuneScreenRunner, key: &str) -> Option<String> {
    runner
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key))
        .and_then(|el| el.text.or(el.label))
}

pub fn has_text(runner: &RuneScreenRunner, text: &str) -> bool {
    runner
        .elements()
        .iter()
        .any(|el| el.text.as_deref() == Some(text))
}

pub fn has_live_text(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().iter().any(|el| {
        !el.exiting
            && (el.text.as_deref() == Some(needle)
                || el.label.as_deref() == Some(needle))
    })
}

pub fn has_text_substr(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().iter().any(|el| {
        !el.exiting
            && (el.text.as_deref().is_some_and(|text| text.contains(needle))
                || el
                    .label
                    .as_deref()
                    .is_some_and(|label| label.contains(needle)))
    })
}

pub fn button_by_label(
    runner: &RuneScreenRunner,
    label: &str,
) -> Option<rune::ElementInfo> {
    runner.elements().into_iter().find(|el| {
        !el.exiting && el.role == "button" && el.label.as_deref() == Some(label)
    })
}

pub fn click_label(runner: &mut RuneScreenRunner, label: &str) {
    let el = button_by_label(runner, label)
        .unwrap_or_else(|| panic!("missing button {label:?}"));
    let key = el.key.expect("button key");
    runner.click(&key).unwrap();
}

pub fn default_root_modules() -> &'static BTreeMap<String, String> {
    static MODULES: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    MODULES.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../client/default/src");
        let mut modules = BTreeMap::new();
        for entry in fs::read_dir(&dir)
            .unwrap_or_else(|err| panic!("read {}: {err}", dir.display()))
        {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("luau") {
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .expect("utf-8 module name")
                .to_owned();
            let source = fs::read_to_string(&path)
                .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
            modules.insert(stem, source);
        }
        assert!(
            modules.contains_key("client"),
            "client/default/src must contain client.luau"
        );
        modules
    })
}

pub fn install_default_root(state: &mut RuneShellState) {
    let root = Root::load(
        Program::v1(
            PackageId::new("heiko-default-root"),
            default_root_modules().clone(),
        ),
        "client".into(),
    )
    .expect("load bundled client/default Luau root");
    state
        .install_local_root(root)
        .expect("install bundled client/default Luau root");
}

pub fn apply_update(
    runner: &mut RuneScreenRunner,
    update: &HostUpdate,
    now: u64,
) {
    runner.state_mut().apply_host_update(update, now);
    runner.invalidate();
    runner.settle();
}

pub fn settle_rt(rt: &mut Runtime<RuneShellState>) {
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);
}

pub fn make_catalog(projects: &[(&str, &str)]) -> Catalog {
    let mut catalog = Catalog::default();
    for (id, name) in projects {
        catalog.projects.push(Project::new(
            ProjectId::from(*id),
            (*name).to_owned(),
            std::iter::empty::<RepoId>(),
        ));
    }
    catalog
}

pub fn make_project_catalog(
    project_id: &str,
    project_name: &str,
    repos: &[&str],
) -> Catalog {
    let project = ProjectId::from(project_id);
    let mut catalog = Catalog::default();
    let mut repo_ids = Vec::with_capacity(repos.len());
    for repo_name in repos {
        let mut repo = Repo::new(*repo_name, "");
        repo.project = project.clone();
        repo_ids.push(repo.id.clone());
        catalog.repos.push(repo);
    }
    catalog
        .projects
        .push(Project::new(project, project_name, repo_ids));
    catalog
}

pub fn new_workspace_state(width: f32, replica_byte: u8) -> RuneShellState {
    RuneShellState::from_workspace(
        HeadlessWorkspace::new(ReplicaId::from_bytes([replica_byte; 16])),
        width,
    )
}

pub fn make_workspace_runner(
    replica_byte: u8,
    viewport: (f32, f32),
    catalog: &Catalog,
    route: Route,
) -> RuneScreenRunner {
    let mut state = new_workspace_state(viewport.0, replica_byte);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog.clone())), 1);
    state.navigate_workspace(route);
    state.take_workspace_events();
    install_default_root(&mut state);
    RuneScreenRunner::new(state, viewport)
}

pub fn make_runner(
    viewport: (f32, f32),
    catalog: &Catalog,
    project: Option<&str>,
    route: Route,
) -> RuneScreenRunner {
    let mut state = RuneShellState::new_workspace(viewport.0);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog.clone())), 1);
    if let Some(project) = project {
        state.select_workspace_project(&ProjectId::from(project));
    }
    state.navigate_workspace(route);
    state.take_workspace_events();
    install_default_root(&mut state);
    RuneScreenRunner::new(state, viewport)
}

pub fn make_run(
    id: &str,
    title: &str,
    project: &str,
    status: RunStatus,
) -> RunView {
    let mut run = RunView::new(RunId(Arc::from(id)), title, "coder", "test");
    run.project = ProjectId::from(project);
    run.status = status;
    run
}

pub fn make_run_state(width: f32, run: RunView) -> RuneShellState {
    let id = run.id.clone();
    let mut state = RuneShellState::new_workspace(width);
    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
    state.navigate_workspace(Route::Run(id));
    state.take_workspace_events();
    state
}

pub fn make_run_runner(viewport: (f32, f32), run: RunView) -> RuneScreenRunner {
    let mut state = make_run_state(viewport.0, run);
    install_default_root(&mut state);
    RuneScreenRunner::new(state, viewport)
}

pub fn assert_no_overflow(runner: &RuneScreenRunner, label: &str) {
    assert!(
        runner.overflow_boxes().is_empty(),
        "{label}: overflow {:?}",
        runner.overflow_boxes()
    );
}

pub fn assert_no_vcs_jargon(runner: &RuneScreenRunner, label: &str) {
    for b in runner.probed_boxes() {
        let lower = b.text.to_ascii_lowercase();
        for banned in [
            "megamerge",
            "squash",
            "rebase",
            "commit",
            "queued",
            "up to date",
            "in sync",
        ] {
            assert!(
                !lower.contains(banned),
                "{label}: UI leaked VCS jargon or unmotivated default telemetry {banned:?} in {:?}",
                b.text
            );
        }
        for word in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
            assert_ne!(
                word, "jj",
                "{label}: UI leaked VCS jargon 'jj' in {:?}",
                b.text
            );
        }
    }
}

pub fn assert_clean_ui(runner: &RuneScreenRunner, label: &str) {
    assert_no_overflow(runner, label);
    assert_no_vcs_jargon(runner, label);
}

pub fn make_waiting_run(id: &str, title: &str, prompt: &str) -> RunView {
    let mut run = RunView::new(
        RunId(Arc::from(id)),
        title.to_owned(),
        "coder",
        "gpt-5.4",
    );
    run.items.push(Item::User(prompt.to_owned()));
    run.items.push(Item::Text("Needs your answer.".to_owned()));
    run
}

pub fn register_luau_root(
    roots: &mut Roots,
    package: &str,
    source: &str,
) -> ClientContribution {
    let identity = ClientContribution {
        package: PackageId::new(package),
        contribution: ContributionId::new("window"),
        api: ApiVersion::V1,
    };
    roots
        .register_luau(
            identity.clone(),
            1,
            BTreeMap::from([("client".into(), source.into())]),
            "client".into(),
        )
        .unwrap();
    identity
}
