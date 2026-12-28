//! heiko-direnv's host half against a fake `direnv`
//! (`tests/fixtures/fake-direnv.sh`): the person is asked once per
//! repository, commands wait while they are asked and while the
//! environment loads, then run through `direnv exec` only when allowed
//! and loaded; a failed load and a "no" run commands as they are. A
//! `direnv deny` is tested against the real direnv
//! (`tests/real_direnv.rs`).

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use heiko_agent::launch::{Launch, Launcher};
use heiko_direnv::{
    NAME,
    host::Host,
    launch::{Direnv, Status},
};
use heiko_ui_plugin::{
    ProjectCtx,
    RepoCtx,
    SavedSettings,
    Services,
    UnscopedHostCx,
};
use serde_json::json;

use crate::common::run;

const FAKE: &str = include_str!("fixtures/fake-direnv.sh");

/// A repository with workspaces, a fake direnv and a host over them.
struct Fixture {
    runtime: tokio::runtime::Runtime,
    dir: tempfile::TempDir,
    repo: RepoCtx,
    saved: SavedSettings,
}

impl Fixture {
    fn new() -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(root.join("checkout")).unwrap();
        let repo = RepoCtx {
            id: heiko_ui_plugin::RepoId("r-a".into()),
            project: heiko_ui_plugin::ProjectId("project".into()),
            purpose: heiko_ui_plugin::RepoPurpose::Code,
            name: "repo".into(),
            checkout: root.join("checkout"),
            dir: root,
        };
        Self {
            runtime,
            dir,
            repo,
            saved: SavedSettings::in_memory(),
        }
    }

    /// The fake direnv, installed in the fixture, writing its data
    /// under the fixture too; `extra` set for every call.
    fn direnv(&self, extra: &[(&str, &str)]) -> Direnv {
        let program = self.dir.path().join("bin/direnv");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, FAKE).unwrap();
        std::fs::set_permissions(
            &program,
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        let mut direnv = Direnv::at(program, &self.dir.path().join("heiko"));
        direnv.user_config = None;
        direnv
            .env
            .push(("XDG_DATA_HOME".into(), self.data().into_os_string()));
        for (key, value) in extra {
            direnv.env.push(((*key).into(), (*value).into()));
        }
        direnv
    }

    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    fn host(&self, direnv: Option<Direnv>) -> Host {
        let store =
            self.runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let cx = UnscopedHostCx::new(
            store,
            self.runtime.handle().clone(),
            Services::default().with(self.saved.clone()),
            self.dir.path().join("heiko"),
            vec![self.project()],
            Arc::new(|_| {}),
        )
        .scoped(heiko_direnv::NAME, &[]);
        self.runtime.block_on(Host::with_direnv(&cx, direnv))
    }

    /// The project of the fixture's one repository.
    fn project(&self) -> ProjectCtx {
        ProjectCtx::of_one(self.repo.clone())
    }

    /// A workspace of the repository, with `envrc` as its `.envrc`.
    fn workspace(&self, name: &str, envrc: Option<&str>) -> PathBuf {
        let dir = self.repo.dir.join("runs").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        if let Some(envrc) = envrc {
            std::fs::write(dir.join(".envrc"), envrc).unwrap();
        }
        dir
    }

    fn launch(&self, launcher: &Arc<dyn Launcher>, dir: &Path) -> Launch {
        self.runtime.block_on(launcher.launch(dir))
    }
}

const PROBE: &str = "export HEIKO_PROBE=1\n";

#[test]
fn failed_settings_write_does_not_grant_permission() {
    let mut fixture = Fixture::new();
    fixture.saved = SavedSettings::new(
        |_, _| None,
        |_, _, _| Box::pin(async { anyhow::bail!("cannot save settings") }),
    );
    let host = fixture.host(Some(fixture.direnv(&[])));
    assert!(
        fixture
            .runtime
            .block_on(host.decide(&fixture.repo.id, true))
            .is_err()
    );
    let dir = fixture.workspace("run", Some(PROBE));
    let run = heiko_agent::tool::RunId("run".into());
    fixture
        .runtime
        .block_on(host.attend(run, &fixture.repo.id, &dir));
    assert_eq!(host.status(&dir), Status::Asking);
}

#[test]
fn a_review_cannot_replace_a_newer_answer() {
    let fixture = Fixture::new();
    let host = fixture.host(Some(fixture.direnv(&[])));
    let dir = fixture.workspace("review", Some(PROBE));
    let id = &fixture.repo.id;
    fixture.runtime.block_on(host.attend(
        heiko_agent::tool::RunId("a".into()),
        id,
        &dir,
    ));
    for (run, preview) in [("b", PROBE), ("a", "other")] {
        let stale = heiko_direnv::Review::new(id, run, preview);
        assert!(fixture.runtime.block_on(host.answer(&stale, true)).is_err());
    }
    assert_eq!(host.status(&dir), Status::Asking);
    let review = heiko_direnv::Review::new(id, "a", PROBE);
    fixture
        .runtime
        .block_on(host.answer(&review, false))
        .unwrap();
    assert!(
        fixture
            .runtime
            .block_on(host.answer(&review, true))
            .is_err()
    );
    assert_eq!(host.status(&dir), Status::Off);
    assert_eq!(
        fixture.saved.read(NAME, None),
        Some(json!({"repos":{"r-a":false}}))
    );
}

#[test]
fn reload_requires_explicit_permission() {
    let fixture = Fixture::new();
    let host = fixture.host(Some(fixture.direnv(&[])));
    let dir = fixture.workspace("run", Some(PROBE));
    let run = heiko_agent::tool::RunId("run".into());
    fixture
        .runtime
        .block_on(host.attend(run, &fixture.repo.id, &dir));
    assert!(host.reload("run").is_err());
    assert_eq!(host.status(&dir), Status::Asking);
    fixture
        .runtime
        .block_on(host.decide(&fixture.repo.id, false))
        .unwrap();
    assert!(host.reload("run").is_err());
    assert_eq!(host.status(&dir), Status::Off);
    fixture
        .runtime
        .block_on(host.decide(&fixture.repo.id, true))
        .unwrap();
    wait_for(&host, &dir, &Status::Ready);
    host.reload("run").unwrap();
    wait_for(&host, &dir, &Status::Ready);
}

#[test]
fn a_checkout_alone_cannot_start_an_environment() {
    use heiko_ui_plugin::{HostHalf, WorkspaceDir};
    let fixture = Fixture::new();
    let host = fixture.host(Some(fixture.direnv(&[])));
    let dir = fixture.workspace("unprivileged", Some(PROBE));
    let mut run = heiko_ui_plugin::testing::run_ctx();
    run.checkout = Some(fixture.repo.clone());
    run.services = Services::default().with(WorkspaceDir(dir));
    let plugins = fixture
        .runtime
        .block_on(heiko_direnv::DirenvHost.agent_plugins(
            &host,
            &run,
            &Default::default(),
        ))
        .unwrap();
    assert!(
        plugins.is_empty(),
        "A file grant started a shell environment"
    );
    let launcher = fixture
        .runtime
        .block_on(host.launcher(&fixture.repo))
        .unwrap();
    run.services = run.services.with(heiko_ui_plugin::RunCommands::Through(
        heiko_ui_plugin::RepoLauncher {
            launcher,
            dir: fixture.repo.checkout.clone(),
        },
    ));
    let plugins = fixture
        .runtime
        .block_on(heiko_direnv::DirenvHost.agent_plugins(
            &host,
            &run,
            &Default::default(),
        ))
        .unwrap();
    assert_eq!(plugins.len(), 1);
}

fn wait_for(host: &Host, dir: &Path, status: &Status) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while &host.status(dir) != status {
        assert!(
            Instant::now() < deadline,
            "{:?}, not {status:?}",
            host.status(dir)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The first command waits for the person; once they allow the
/// repository, it runs in the environment, the answer is kept, and the
/// repository's other workspaces are not asked again.
#[test]
fn the_person_is_asked_once_then_commands_run_in_the_environment() {
    let fixture = Fixture::new();
    let host = fixture.host(Some(fixture.direnv(&[])));
    let launcher = fixture
        .runtime
        .block_on(host.launcher(&fixture.repo))
        .expect("direnv is installed");
    let first = fixture.workspace("first", Some(PROBE));

    let waiting = {
        let launcher = launcher.clone();
        let first = first.clone();
        fixture
            .runtime
            .spawn(async move { launcher.launch(&first).await })
    };
    wait_for(&host, &first, &Status::Asking);

    // Only a launch that waited for the answer goes through direnv: one
    // made while asking would run the command as it is.
    fixture
        .runtime
        .block_on(host.decide(&fixture.repo.id, true))
        .unwrap();
    let launch = fixture.runtime.block_on(waiting).unwrap();
    assert_eq!(
        launch.prefix[1..3],
        ["exec".into(), first.clone().into_os_string()]
    );
    assert_eq!(run(&launch, &first, "echo $HEIKO_PROBE"), "1");
    assert_eq!(host.status(&first), Status::Ready);
    assert_eq!(
        fixture.saved.read(NAME, None),
        Some(json!({ "repos": { "r-a": true } }))
    );

    // Another workspace loads without asking.
    let second = fixture.workspace("second", Some(PROBE));
    let launch = fixture.launch(&launcher, &second);
    assert_eq!(run(&launch, &second, "echo $HEIKO_PROBE"), "1");

    // A host made again keeps the answer.
    let again = fixture.host(Some(fixture.direnv(&[])));
    let third = fixture.workspace("third", Some(PROBE));
    let launch = fixture.launch(
        &fixture
            .runtime
            .block_on(again.launcher(&fixture.repo))
            .unwrap(),
        &third,
    );
    assert_eq!(run(&launch, &third, "echo $HEIKO_PROBE"), "1");
}

/// "Run without it": commands run as they are, and the environment is
/// never loaded.
#[test]
fn without_the_persons_leave_commands_run_as_they_are() {
    let fixture = Fixture::new();
    let log = fixture.dir.path().join("calls");
    let host = fixture.host(Some(
        fixture.direnv(&[("FAKE_DIRENV_LOG", log.to_str().unwrap())]),
    ));
    let launcher = fixture
        .runtime
        .block_on(host.launcher(&fixture.repo))
        .unwrap();
    let dir = fixture.workspace("a", Some(PROBE));
    fixture
        .runtime
        .block_on(host.decide(&fixture.repo.id, false))
        .unwrap();
    let launch = fixture.launch(&launcher, &dir);
    assert_eq!(launch, Launch::default());
    assert_eq!(run(&launch, &dir, "echo ${HEIKO_PROBE:-none}"), "none");
    assert_eq!(host.status(&dir), Status::Off);
    assert!(!log.exists(), "direnv never ran");

    // Allowed later from the menu: it loads.
    fixture
        .runtime
        .block_on(host.decide(&fixture.repo.id, true))
        .unwrap();
    wait_for(&host, &dir, &Status::Ready);
    let launch = fixture.launch(&launcher, &dir);
    assert_eq!(run(&launch, &dir, "echo $HEIKO_PROBE"), "1");
}

/// A command waits while the environment loads, and runs in it once
/// it has: the fake direnv's load waits for a file the test makes.
#[test]
fn a_command_waits_while_the_environment_loads() {
    let fixture = Fixture::new();
    let gate = fixture.dir.path().join("loaded");
    let host = fixture.host(Some(
        fixture.direnv(&[("FAKE_DIRENV_GATE", gate.to_str().unwrap())]),
    ));
    fixture
        .runtime
        .block_on(host.decide(&fixture.repo.id, true))
        .unwrap();
    let launcher = fixture
        .runtime
        .block_on(host.launcher(&fixture.repo))
        .unwrap();
    let dir = fixture.workspace("slow", Some(PROBE));
    let waiting = {
        let (launcher, dir) = (launcher.clone(), dir.clone());
        fixture
            .runtime
            .spawn(async move { launcher.launch(&dir).await })
    };
    wait_for(&host, &dir, &Status::Loading);
    assert!(!waiting.is_finished(), "the command waits for the load");
    std::fs::write(&gate, "").unwrap();
    let launch = fixture.runtime.block_on(waiting).unwrap();
    assert_eq!(host.status(&dir), Status::Ready);
    assert_eq!(run(&launch, &dir, "echo $HEIKO_PROBE"), "1");
}

#[test]
fn a_revoked_or_closed_workspace_releases_waiting_commands() {
    for close in [false, true] {
        let fixture = Fixture::new();
        let gate = fixture.dir.path().join("blocked");
        let host = fixture.host(Some(
            fixture.direnv(&[("FAKE_DIRENV_GATE", gate.to_str().unwrap())]),
        ));
        fixture
            .runtime
            .block_on(host.decide(&fixture.repo.id, true))
            .unwrap();
        let launcher = fixture
            .runtime
            .block_on(host.launcher(&fixture.repo))
            .unwrap();
        let dir = fixture.workspace("waiting", Some(PROBE));
        let path = dir.clone();
        let waiting = fixture
            .runtime
            .spawn(async move { launcher.launch(&path).await });
        wait_for(&host, &dir, &Status::Loading);
        if close {
            host.forget_workspace(&dir);
        } else {
            fixture
                .runtime
                .block_on(host.decide(&fixture.repo.id, false))
                .unwrap();
        }
        let launch = fixture.runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(2), waiting)
                .await
                .unwrap()
                .unwrap()
        });
        assert_eq!(launch, Launch::default());
        assert_eq!(
            host.status(&dir),
            if close { Status::Unknown } else { Status::Off }
        );
    }
}

/// A load asked for while one runs (the person allowed the repository
/// again after editing `.envrc`, say) runs once that one ends: direnv
/// exports twice, and the workspace ends ready.
#[test]
fn a_load_asked_for_while_one_runs_runs_after_it() {
    let fixture = Fixture::new();
    let gate = fixture.dir.path().join("loaded");
    let log = fixture.dir.path().join("calls");
    let host = fixture.host(Some(fixture.direnv(&[
        ("FAKE_DIRENV_GATE", gate.to_str().unwrap()),
        ("FAKE_DIRENV_LOG", log.to_str().unwrap()),
    ])));
    fixture
        .runtime
        .block_on(host.decide(&fixture.repo.id, true))
        .unwrap();
    let launcher = fixture
        .runtime
        .block_on(host.launcher(&fixture.repo))
        .unwrap();
    let dir = fixture.workspace("edited", Some(PROBE));
    let waiting = {
        let (launcher, dir) = (launcher.clone(), dir.clone());
        fixture
            .runtime
            .spawn(async move { launcher.launch(&dir).await })
    };
    wait_for(&host, &dir, &Status::Loading);
    std::fs::write(dir.join(".envrc"), "export HEIKO_PROBE=2\n").unwrap();
    fixture
        .runtime
        .block_on(host.decide(&fixture.repo.id, true))
        .unwrap();
    std::fs::write(&gate, "").unwrap();
    let launch = fixture.runtime.block_on(waiting).unwrap();
    wait_for(&host, &dir, &Status::Ready);
    let exports = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter(|call| *call == "export")
        .count();
    assert_eq!(exports, 2, "loaded again after the first load");
    assert_eq!(run(&launch, &dir, "echo $HEIKO_PROBE"), "2");
}

/// A load that fails says how, with direnv's last lines, and commands
/// run without the environment.
#[test]
fn a_failed_load_runs_commands_without_it() {
    let fixture = Fixture::new();
    let host = fixture.host(Some(fixture.direnv(&[])));
    fixture
        .runtime
        .block_on(host.decide(&fixture.repo.id, true))
        .unwrap();
    let launcher = fixture
        .runtime
        .block_on(host.launcher(&fixture.repo))
        .unwrap();
    let dir =
        fixture.workspace("broken", Some("echo 'no flake here' >&2\nexit 3\n"));
    let launch = fixture.launch(&launcher, &dir);
    assert_eq!(launch, Launch::default());
    assert_eq!(
        host.status(&dir),
        Status::Failed {
            status: "direnv exited 3".into(),
            output: "no flake here".into(),
        }
    );
}

/// Without direnv the plugin is off; without an `.envrc` nothing waits.
#[test]
fn nothing_to_load_changes_nothing() {
    let fixture = Fixture::new();
    let host = fixture.host(None);
    assert!(
        fixture
            .runtime
            .block_on(host.launcher(&fixture.repo))
            .is_none()
    );
    assert!(!host.installed());
    let host = fixture.host(Some(fixture.direnv(&[])));
    let dir = fixture.workspace("plain", None);
    let launch = fixture.launch(
        &fixture
            .runtime
            .block_on(host.launcher(&fixture.repo))
            .unwrap(),
        &dir,
    );
    assert_eq!(launch, Launch::default());
    assert!(host.installed());
}

#[test]
fn a_grant_does_not_follow_a_reused_name() {
    let fixture = Fixture::new();
    let host = fixture.host(Some(fixture.direnv(&[])));
    let root = fixture.dir.path().join("other");
    std::fs::create_dir_all(root.join("runs/a")).unwrap();
    std::fs::write(root.join("runs/a/.envrc"), "export B=2\n").unwrap();
    let other = RepoCtx {
        id: heiko_ui_plugin::RepoId("other".into()),
        name: fixture.repo.name.clone(),
        checkout: root.join("checkout"),
        dir: root.clone(),
        ..fixture.repo.clone()
    };
    let theirs = fixture.runtime.block_on(host.launcher(&other)).unwrap();
    let asked = root.join("runs/a");
    let waiting = {
        let asked = asked.clone();
        fixture
            .runtime
            .spawn(async move { theirs.launch(&asked).await })
    };
    wait_for(&host, &asked, &Status::Asking);

    fixture
        .runtime
        .block_on(host.decide(&fixture.repo.id, true))
        .unwrap();
    let mine = fixture
        .runtime
        .block_on(host.launcher(&fixture.repo))
        .unwrap();
    let dir = fixture.workspace("a", Some(PROBE));
    fixture.launch(&mine, &dir);
    assert_eq!(host.status(&dir), Status::Ready);
    assert_eq!(host.status(&asked), Status::Asking);
    assert_eq!(
        fixture.saved.read(NAME, None),
        Some(json!({ "repos": { "r-a": true } }))
    );
    waiting.abort();
}

/// heiko's configuration is the person's with the allowed repositories
/// whitelisted, and loses them once they are no longer allowed.
#[test]
fn the_configuration_mirrors_the_persons_and_allows_the_repositories() {
    let fixture = Fixture::new();
    let user = fixture.dir.path().join("user");
    std::fs::create_dir_all(user.join("lib")).unwrap();
    std::fs::write(user.join("direnv.toml"), "[global]\nload_dotenv = true\n")
        .unwrap();
    let mut direnv = fixture.direnv(&[]);
    direnv.user_config = Some(user.clone());
    let config = direnv.config.join("direnv.toml");
    let host = fixture.host(Some(direnv.clone()));
    fixture
        .runtime
        .block_on(host.launcher(&fixture.repo))
        .unwrap();
    let read = || -> toml::Table {
        std::fs::read_to_string(&config).unwrap().parse().unwrap()
    };
    assert_eq!(read()["global"]["load_dotenv"].as_bool(), Some(true));
    assert_eq!(read()["whitelist"]["prefix"].as_array().unwrap().len(), 0);
    assert_eq!(
        std::fs::read_link(direnv.config.join("lib")).unwrap(),
        user.join("lib")
    );
    // The person has no `direnvrc`, so there is no link to one, not
    // even a dangling one.
    assert!(std::fs::symlink_metadata(direnv.config.join("direnvrc")).is_err());

    fixture
        .runtime
        .block_on(host.decide(&fixture.repo.id, true))
        .unwrap();
    let prefixes = read()["whitelist"]["prefix"].clone();
    assert_eq!(
        prefixes,
        toml::Value::Array(vec![
            format!("{}/", fixture.repo.dir.display()).into(),
        ])
    );
    fixture
        .runtime
        .block_on(host.decide(&fixture.repo.id, false))
        .unwrap();
    assert_eq!(read()["whitelist"]["prefix"].as_array().unwrap().len(), 0);
}

/// The case found: a workspace forgotten while it loaded and looked at
/// again started its numbers over, so the old load, ending, matched the
/// new workspace's number and wrote its outcome over the new one's.
#[test]
fn a_load_of_a_forgotten_workspace_says_nothing_of_its_next() {
    let fixture = Fixture::new();
    let gate = fixture.dir.path().join("loaded");
    let host = fixture.host(Some(
        fixture.direnv(&[("FAKE_DIRENV_GATE", gate.to_str().unwrap())]),
    ));
    fixture
        .runtime
        .block_on(host.decide(&fixture.repo.id, true))
        .unwrap();
    let launcher = fixture
        .runtime
        .block_on(host.launcher(&fixture.repo))
        .unwrap();
    let dir = fixture.workspace("again", Some(PROBE));
    let first = {
        let (launcher, dir) = (launcher.clone(), dir.clone());
        fixture
            .runtime
            .spawn(async move { launcher.launch(&dir).await })
    };
    wait_for(&host, &dir, &Status::Loading);

    host.forget_workspace(&dir);
    fixture
        .runtime
        .block_on(host.decide(&fixture.repo.id, false))
        .unwrap();
    let _ = fixture.launch(&launcher, &dir);
    assert_eq!(host.status(&dir), Status::Off);

    std::fs::write(&gate, "").unwrap();
    let _ = fixture.runtime.block_on(first).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(host.status(&dir), Status::Off, "the old load said nothing");
}

/// The case found: a workspace with no `.envrc` when first looked at
/// never loaded one written later, even once the repository was allowed.
#[test]
fn an_envrc_written_after_the_first_look_loads_once_allowed() {
    let fixture = Fixture::new();
    let host = fixture.host(Some(fixture.direnv(&[])));
    let launcher = fixture
        .runtime
        .block_on(host.launcher(&fixture.repo))
        .unwrap();
    let dir = fixture.workspace("later", None);
    let id = heiko_agent::tool::RunId("run".into());
    fixture
        .runtime
        .block_on(host.attend(id, &fixture.repo.id, &dir));
    assert_eq!(host.status(&dir), Status::Absent);

    std::fs::write(dir.join(".envrc"), PROBE).unwrap();
    fixture
        .runtime
        .block_on(host.decide(&fixture.repo.id, true))
        .unwrap();
    wait_for(&host, &dir, &Status::Ready);
    let launch = fixture.launch(&launcher, &dir);
    assert_eq!(run(&launch, &dir, "echo $HEIKO_PROBE"), "1");
}

/// A workspace that had nothing to load when its run started, given an
/// `.envrc` later, is looked at again by the next command: the person
/// is asked.
#[test]
fn a_command_after_an_envrc_appears_looks_again() {
    let fixture = Fixture::new();
    let host = fixture.host(Some(fixture.direnv(&[])));
    let launcher = fixture
        .runtime
        .block_on(host.launcher(&fixture.repo))
        .unwrap();
    let dir = fixture.workspace("appears", None);
    fixture.runtime.block_on(host.attend(
        heiko_agent::tool::RunId("run".into()),
        &fixture.repo.id,
        &dir,
    ));
    assert_eq!(host.status(&dir), Status::Absent);

    std::fs::write(dir.join(".envrc"), PROBE).unwrap();
    let waiting = {
        let (launcher, dir) = (launcher.clone(), dir.clone());
        fixture
            .runtime
            .spawn(async move { launcher.launch(&dir).await })
    };
    wait_for(&host, &dir, &Status::Asking);
    fixture
        .runtime
        .block_on(host.decide(&fixture.repo.id, true))
        .unwrap();
    let launch = fixture.runtime.block_on(waiting).unwrap();
    assert_eq!(run(&launch, &dir, "echo $HEIKO_PROBE"), "1");
}

/// The direnv host's workspaces against a model of where each settles:
/// runs looking at two workspaces, `.envrc`s written later, the person
/// allowing or not, workspaces forgotten and looked at again, and loads
/// that end only when their gate opens, in any order. Once every gate
/// opens, each workspace stands where the model says, and none panicked
/// on the way.
struct Workspaces {
    fixture: Fixture,
    host: Host,
    gates: PathBuf,
    dirs: Vec<PathBuf>,
    /// The model, by workspace: looked at (not forgotten since), and
    /// whether an `.envrc` was there when last looked at.
    looked: Vec<bool>,
    saw: Vec<bool>,
    envrc: Vec<bool>,
    decided: Option<bool>,
    runs: usize,
}

impl Workspaces {
    fn new() -> Self {
        let fixture = Fixture::new();
        let gates = fixture.dir.path().join("gates");
        std::fs::create_dir_all(&gates).unwrap();
        let host = fixture.host(Some(
            fixture.direnv(&[("FAKE_DIRENV_GATES", gates.to_str().unwrap())]),
        ));
        let dirs = vec![
            fixture.workspace("one", None),
            fixture.workspace("two", None),
        ];
        Self {
            fixture,
            host,
            gates,
            dirs,
            looked: vec![false; 2],
            saw: vec![false; 2],
            envrc: vec![false; 2],
            decided: None,
            runs: 0,
        }
    }

    fn expected(&self, at: usize) -> Status {
        if !self.looked[at] {
            Status::Unknown
        } else if !self.saw[at] {
            Status::Absent
        } else {
            match self.decided {
                None => Status::Asking,
                Some(false) => Status::Off,
                Some(true) => Status::Ready,
            }
        }
    }
}

#[hegel::state_machine]
impl Workspaces {
    /// A run starts in a workspace.
    #[rule(weight = 3)]
    fn a_run_looks(&mut self, tc: hegel::TestCase) {
        let at = tc.draw(hegel::generators::integers::<usize>().max_value(1));
        self.runs += 1;
        let run = heiko_agent::tool::RunId(format!("run-{}", self.runs).into());
        let dir = self.dirs[at].clone();
        self.fixture.runtime.block_on(self.host.attend(
            run,
            &self.fixture.repo.id,
            &dir,
        ));
        // Looked at again only when it was never looked at, or had
        // nothing to load and has an `.envrc` now.
        if !self.looked[at] || (!self.saw[at] && self.envrc[at]) {
            self.saw[at] = self.envrc[at];
        }
        self.looked[at] = true;
    }

    #[rule(weight = 2)]
    fn an_envrc_is_written(&mut self, tc: hegel::TestCase) {
        let at = tc.draw(hegel::generators::integers::<usize>().max_value(1));
        std::fs::write(self.dirs[at].join(".envrc"), PROBE).unwrap();
        self.envrc[at] = true;
    }

    #[rule(weight = 2)]
    fn the_person_decides(&mut self, tc: hegel::TestCase) {
        let load = tc.draw(hegel::generators::booleans());
        self.fixture
            .runtime
            .block_on(self.host.decide(&self.fixture.repo.id, load))
            .unwrap();
        self.decided = Some(load);
        for at in 0..2 {
            if self.looked[at] && !self.saw[at] && self.envrc[at] {
                self.saw[at] = true;
            }
        }
    }

    #[rule]
    fn a_workspace_is_forgotten(&mut self, tc: hegel::TestCase) {
        let at = tc.draw(hegel::generators::integers::<usize>().max_value(1));
        self.host.forget_workspace(&self.dirs[at]);
        self.looked[at] = false;
        self.saw[at] = false;
    }

    /// A workspace's loads go through, or wait, from now on.
    #[rule(weight = 2)]
    fn a_gate_moves(&mut self, tc: hegel::TestCase) {
        let at = tc.draw(hegel::generators::integers::<usize>().max_value(1));
        let gate = self.gates.join(self.dirs[at].file_name().unwrap());
        if tc.draw(hegel::generators::booleans()) {
            std::fs::write(gate, "").unwrap();
        } else {
            let _ = std::fs::remove_file(gate);
        }
    }

    /// Every gate opens and the loads end: each workspace stands where
    /// the model says.
    #[rule]
    fn everything_settles(&mut self, _tc: hegel::TestCase) {
        for dir in &self.dirs {
            std::fs::write(self.gates.join(dir.file_name().unwrap()), "")
                .unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        for at in 0..2 {
            let want = self.expected(at);
            while self.host.status(&self.dirs[at]) != want {
                assert!(
                    Instant::now() < deadline,
                    "workspace {at} is {:?}, not {want:?}",
                    self.host.status(&self.dirs[at])
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

#[hegel::test(test_cases = 200)]
fn direnv_workspaces_settle_where_the_model_says(tc: hegel::TestCase) {
    hegel::stateful::machine(Workspaces::new())
        .steps(12)
        .run(tc);
}

/// Granting a prefix must never allow a sibling with a longer name.
#[test]
fn granting_and_revoking_a_repository_stays_inside_its_checkout_prefix() {
    let fixture = Fixture::new();
    let shared = fixture.dir.path().join("heiko");
    let project_id = heiko_ui_plugin::ProjectId("proj-multi".into());
    let app_root = fixture.dir.path().join("repos/app");
    let admin_root = fixture.dir.path().join("repos/app-admin");
    std::fs::create_dir_all(app_root.join("checkout")).unwrap();
    std::fs::create_dir_all(admin_root.join("checkout")).unwrap();

    let app = RepoCtx {
        id: heiko_ui_plugin::RepoId("r-app".into()),
        project: project_id.clone(),
        purpose: heiko_ui_plugin::RepoPurpose::Code,
        name: "app".into(),
        checkout: app_root.join("checkout"),
        dir: app_root,
    };
    let app_admin = RepoCtx {
        id: heiko_ui_plugin::RepoId("r-admin".into()),
        project: project_id.clone(),
        purpose: heiko_ui_plugin::RepoPurpose::Code,
        name: "app-admin".into(),
        checkout: admin_root.join("checkout"),
        dir: admin_root,
    };
    let project = ProjectCtx {
        id: project_id,
        name: "multi".into(),
        repos: vec![app.clone(), app_admin.clone()],
    };

    let direnv = fixture.direnv(&[]);
    let store = fixture
        .runtime
        .block_on(heiko_store_sqlite::memory())
        .unwrap();
    let cx = UnscopedHostCx::new(
        store,
        fixture.runtime.handle().clone(),
        Services::default().with(fixture.saved.clone()),
        shared,
        vec![project],
        Arc::new(|_| {}),
    )
    .scoped(NAME, &[]);
    let host = fixture
        .runtime
        .block_on(Host::with_direnv(&cx, Some(direnv.clone())));

    let app_ws = fixture.dir.path().join("repos/app/runs/task");
    let admin_ws = fixture.dir.path().join("repos/app-admin/runs/task");
    std::fs::create_dir_all(&app_ws).unwrap();
    std::fs::create_dir_all(&admin_ws).unwrap();
    std::fs::write(app_ws.join(".envrc"), "export APP_ENV=loaded\n").unwrap();
    std::fs::write(admin_ws.join(".envrc"), "export ADMIN_ENV=secret\n")
        .unwrap();

    // Allow `app`, deny `app-admin`.
    fixture
        .runtime
        .block_on(host.decide(&app.id, true))
        .unwrap();
    fixture
        .runtime
        .block_on(host.decide(&app_admin.id, false))
        .unwrap();

    let app_launcher = fixture.runtime.block_on(host.launcher(&app)).unwrap();
    let admin_launcher =
        fixture.runtime.block_on(host.launcher(&app_admin)).unwrap();

    let app_launch = fixture.launch(&app_launcher, &app_ws);
    assert_eq!(host.status(&app_ws), Status::Ready);
    assert_eq!(run(&app_launch, &app_ws, "echo $APP_ENV"), "loaded");

    let admin_launch = fixture.launch(&admin_launcher, &admin_ws);
    assert_eq!(host.status(&admin_ws), Status::Off);
    assert_eq!(admin_launch, Launch::default());
    assert_eq!(
        run(&admin_launch, &admin_ws, "echo ${ADMIN_ENV:-blocked}"),
        "blocked"
    );

    // Verify `direnv status --json` directly in `app-admin` sees `allowed: 1`
    // (not whitelisted even though `app` is a string prefix of `app-admin`).
    let status_out = std::process::Command::new(&direnv.program)
        .args(["status", "--json"])
        .current_dir(&admin_ws)
        .envs(direnv.env(&admin_ws))
        .output()
        .unwrap();
    let parsed: serde_json::Value =
        serde_json::from_slice(&status_out.stdout).unwrap();
    assert_eq!(parsed["state"]["foundRC"]["allowed"].as_u64(), Some(1));

    // Revoking `app` removes its checkout from the whitelist too.
    fixture
        .runtime
        .block_on(host.decide(&app.id, false))
        .unwrap();
    assert_eq!(host.status(&app_ws), Status::Off);
    let revoked_out = std::process::Command::new(&direnv.program)
        .args(["status", "--json"])
        .current_dir(&app_ws)
        .envs(direnv.env(&app_ws))
        .output()
        .unwrap();
    let revoked_parsed: serde_json::Value =
        serde_json::from_slice(&revoked_out.stdout).unwrap();
    assert_eq!(
        revoked_parsed["state"]["foundRC"]["allowed"].as_u64(),
        Some(1)
    );
}
