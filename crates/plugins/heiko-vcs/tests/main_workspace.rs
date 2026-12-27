//! The main chat's workspace (`docs/reference/vcs.md`, "Checkouts" and
//! "A repository's main chat"; ADR 0043, "Where things live"): it is
//! `heiko-main`, in `main/`, and jj's `default` workspace is never heiko's.
//!
//! - Independent commits leave the main checkout and its Git HEAD alone.
//! - The jj CLI of jj-lib's version lists `heiko-main` and works in
//!   `main/`. heiko's `forget_workspace` leaves the workspace store as `jj
//!   workspace remove` does, and as `jj workspace forget` does but for
//!   the forgotten name, which `forget` keeps on purpose, for `jj undo`.
//! - A sweep never forgets a workspace the person made with `jj
//!   workspace add`, wherever it is, nor deletes its directory.
//!
//! Where that CLI is not installed, the tests that need it say they did
//! not run. Each world lives in a temporary directory and reads no real
//! config.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use hegel::{TestCase, generators as gs};
use heiko_agent::tool::RunId;
use heiko_testing::{block_on_io, git::git};
use heiko_ui_plugin::vcs::{Keep, Owner, Standing};
use heiko_vcs::{CheckoutRepo, Head, MAIN_WORKSPACE};
use jj_lib::{
    ref_name::WorkspaceName,
    simple_workspace_store::SimpleWorkspaceStore,
    workspace_store::WorkspaceStore as _,
};

use crate::common::{IsolatedWorld, jj_cli};

/// A source repository, and the config every checkout and the jj CLI
/// read here.
struct World(IsolatedWorld);

impl std::ops::Deref for World {
    type Target = IsolatedWorld;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl World {
    fn new() -> Self {
        Self(IsolatedWorld::with_src(&[
            ("a.txt", "one\n"),
            ("dir/b.txt", "two\n"),
        ]))
    }

    /// A checkout imported from the source, at `name`, with its main chat
    /// caught up with trunk as the host does before its first turn,
    /// which writes `.jj/heiko-moved-onto`.
    fn import(&self, name: &str) -> CheckoutRepo {
        self.0.import_caught_up(name).0
    }

    /// The view's working-copy commits by workspace, as jj-lib reads
    /// them in `main`.
    fn view(&self, main: &Path) -> BTreeMap<String, String> {
        self.0.view_wc_commits(main)
    }
}

/// Where the workspace store of the repository in `main` has each of
/// `names`, from `root`.
fn store(
    main: &Path,
    root: &Path,
    names: &BTreeSet<String>,
) -> BTreeMap<String, Option<PathBuf>> {
    let store = SimpleWorkspaceStore::load(
        &main.join(".jj").join("repo").join("workspace_store"),
    )
    .unwrap();
    names
        .iter()
        .map(|name| {
            let path = store
                .get_workspace_path(WorkspaceName::new(name))
                .unwrap()
                .map(|path| path.strip_prefix(root).unwrap().to_owned());
            (name.clone(), path)
        })
        .collect()
}

#[test]
fn independent_commits_leave_the_main_checkout_alone() {
    let world = World::new();
    for name in ["clean", "dirty"] {
        let checkout = world.import(name);
        let main = checkout.main_dir();
        let branch = checkout.trunk_name().unwrap();
        let before = git(main, &["rev-parse", "HEAD"]);
        let other = checkout.add_workspace("other", &before).unwrap();
        let file = main.join("a.txt");
        if name == "dirty" {
            std::fs::write(&file, "uncommitted\n").unwrap();
        }
        let original = std::fs::read(&file).unwrap();
        std::fs::write(other.root().join("a.txt"), "other\n").unwrap();
        block_on_io(
            other.commit_all("other", Head::Run(RunId("other".into()))),
        )
        .unwrap();
        assert_eq!(git(main, &["rev-parse", "HEAD"]), before);
        assert_eq!(checkout.trunk().unwrap(), before);
        assert_eq!(std::fs::read(&file).unwrap(), original);

        let vcs = world.vcs(main);
        std::fs::write(&file, "main\n").unwrap();
        let committed = block_on_io(vcs.commit_all("main", branch)).unwrap();
        assert_eq!(git(main, &["rev-parse", "HEAD"]), committed.commit_id);
        assert_eq!(git(main, &["show", "HEAD:a.txt"]), "main");
        assert!(git(main, &["status", "--porcelain"]).is_empty());
        assert_eq!(
            std::fs::read(other.root().join("a.txt")).unwrap(),
            b"other\n"
        );
    }
}

/// A checkout with runs `r<n>` that heiko made and workspaces `p<n>` that
/// the person added with the jj CLI.
struct Shared {
    world: World,
    checkout: CheckoutRepo,
    runs: BTreeSet<String>,
    persons: BTreeMap<String, PathBuf>,
    /// How many workspaces were added: the next one's number.
    made: usize,
}

/// Where the person puts a workspace of theirs.
#[derive(Debug, Clone, Copy, hegel::PrettyPrintable)]
enum Place {
    /// Beside `main/`, in the checkout's directory.
    Beside,
    /// In heiko's runs directory, under a name of the directory's own.
    InRuns,
    /// Outside the checkout.
    Outside,
}

impl Shared {
    fn new() -> Self {
        let world = World::new();
        let checkout = world.import("p");
        Self {
            world,
            checkout,
            runs: BTreeSet::new(),
            persons: BTreeMap::new(),
            made: 0,
        }
    }

    fn add_run(&mut self) -> String {
        let name = format!("r{}", self.made);
        self.made += 1;
        let trunk = self.checkout.trunk().unwrap();
        self.checkout.add_workspace(&name, &trunk).unwrap();
        self.runs.insert(name.clone());
        name
    }

    fn add_persons_workspace(
        &mut self,
        jj: &Path,
        place: Place,
        colocate: bool,
    ) {
        let n = self.made;
        self.made += 1;
        let name = format!("p{n}");
        let dir = match place {
            Place::Beside => self.world.root.join("p").join(&name),
            Place::InRuns => {
                self.world.root.join("p/runs").join(format!("x{n}"))
            }
            Place::Outside => self.world.root.join("elsewhere").join(&name),
        };
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        let flag = if colocate {
            "--colocate"
        } else {
            "--no-colocate"
        };
        self.world.jj(
            jj,
            self.checkout.main_dir(),
            &[
                "workspace",
                "add",
                "--name",
                &name,
                flag,
                dir.to_str().unwrap(),
            ],
        );
        self.persons.insert(name, dir);
    }

    /// Every workspace's name.
    fn names(&self) -> BTreeSet<String> {
        self.runs
            .iter()
            .chain(self.persons.keys())
            .cloned()
            .chain([MAIN_WORKSPACE.to_owned()])
            .collect()
    }

    /// The checkout holds what the model says: its view names the main
    /// chat's workspace, the runs' and the person's; `workspaces` lists
    /// the runs'; every directory of theirs is there.
    fn check(&self, what: &str) {
        let main = self.checkout.main_dir();
        let view: BTreeSet<String> =
            self.world.view(main).into_keys().collect();
        assert_eq!(view, self.names(), "{what}: the view");
        assert_eq!(
            self.checkout.workspaces().unwrap(),
            self.runs.iter().cloned().collect::<Vec<_>>(),
            "{what}: the runs' workspaces"
        );
        for (name, dir) in &self.persons {
            assert!(dir.join(".jj").is_dir(), "{what}: {name}'s directory");
        }
        for name in &self.runs {
            assert!(
                self.checkout.workspace_dir(name).join(".jj").is_dir(),
                "{what}: {name}'s directory"
            );
        }
        assert!(main.join(".jj").is_dir(), "{what}: main/");
    }
}

/// heiko forgetting a run's workspace leaves the workspace store as `jj
/// workspace remove` leaves it, and as `jj workspace forget` does but
/// for the name it forgot, which `forget` keeps.
#[hegel::test(
    test_cases = 10,
    suppress_health_check = [hegel::HealthCheck::TooSlow]
)]
fn heiko_forgets_a_run_as_jj_workspace_remove_does(tc: TestCase) {
    let Some(jj) = jj_cli::matching_jj() else {
        eprintln!("no jj CLI of jj-lib's version: did not compare");
        return;
    };
    // Runs and the person's workspaces, interleaved: `true` is a run.
    let adds: Vec<(bool, Place, bool)> = tc.draw(
        gs::vecs(gs::tuples3(
            gs::booleans(),
            gs::sampled_from(vec![
                Place::Beside,
                Place::InRuns,
                Place::Outside,
            ]),
            gs::booleans(),
        ))
        .min_size(1)
        .max_size(4),
    );
    let pick: usize = tc.draw(gs::integers().max_value(3));
    let worlds: Vec<Shared> = (0..3)
        .map(|_| {
            let mut shared = Shared::new();
            let mut first = true;
            for (run, place, colocate) in &adds {
                if *run || first {
                    shared.add_run();
                    first = false;
                } else {
                    shared.add_persons_workspace(&jj, *place, *colocate);
                }
            }
            shared
        })
        .collect();
    let runs: Vec<&String> = worlds[0].runs.iter().collect();
    let gone = runs[pick % runs.len()].clone();
    let names = worlds[0].names();
    let [by_heiko, by_remove, by_forget] = &worlds[..] else {
        unreachable!()
    };
    by_heiko
        .checkout
        .forget_workspace(&heiko_vcs::RunWorkspaceName::new(&gone).unwrap())
        .unwrap();
    let main = |shared: &Shared| shared.checkout.main_dir().to_owned();
    by_heiko
        .world
        .jj(&jj, &main(by_remove), &["workspace", "remove", &gone]);
    by_heiko
        .world
        .jj(&jj, &main(by_forget), &["workspace", "forget", &gone]);
    let stores: Vec<_> = worlds
        .iter()
        .map(|shared| store(&main(shared), &shared.world.root, &names))
        .collect();
    assert_eq!(
        stores[0], stores[1],
        "heiko's forget and `jj workspace remove`"
    );
    assert_eq!(stores[0][&gone], None);
    let mut forgotten = stores[2].clone();
    assert!(forgotten[&gone].is_some(), "`jj workspace forget` keeps it");
    forgotten.insert(gone.clone(), None);
    assert_eq!(
        stores[0], forgotten,
        "heiko's forget and `jj workspace forget`"
    );
    // The CLI lists the same workspaces in each.
    let listed: Vec<String> = worlds
        .iter()
        .map(|shared| {
            shared.world.jj(
                &jj,
                &main(shared),
                &["workspace", "list", "-T", r#"name ++ "\n""#],
            )
        })
        .collect();
    assert_eq!(listed[0], listed[1]);
    assert_eq!(listed[0], listed[2]);
    assert!(!listed[0].lines().any(|name| name == gone));
    for shared in &worlds[..2] {
        assert!(!shared.checkout.workspace_dir(&gone).exists());
    }
}

/// One step of the person's and heiko's in a shared checkout.
#[derive(Debug, Clone, hegel::PrettyPrintable)]
enum Turn {
    Run,
    Person {
        place: Place,
        colocate: bool,
    },
    /// The sweep, with each run's standing: kept, landed, discarded or
    /// no owner at all.
    Sweep(Vec<u8>),
    /// `forget_workspace` of one of the names, the person's included.
    Forget(usize),
}

#[hegel::composite]
fn turn(tc: &TestCase) -> Turn {
    match tc.draw(gs::integers::<u8>().max_value(3)) {
        0 => Turn::Run,
        1 => Turn::Person {
            place: tc.draw(gs::sampled_from(vec![
                Place::Beside,
                Place::InRuns,
                Place::Outside,
            ])),
            colocate: tc.draw(gs::booleans()),
        },
        2 => Turn::Sweep(
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(3)).max_size(6)),
        ),
        _ => Turn::Forget(tc.draw(gs::integers::<usize>().max_value(8))),
    }
}

/// A sweep, and `forget_workspace`, never take a workspace the person
/// made, wherever they put it, nor the main chat's; the runs' go as the
/// sweep's rule says.
#[hegel::test(
    test_cases = 15,
    suppress_health_check = [hegel::HealthCheck::TooSlow]
)]
fn a_sweep_never_forgets_the_persons_workspaces(tc: TestCase) {
    let Some(jj) = jj_cli::matching_jj() else {
        eprintln!("no jj CLI of jj-lib's version: did not compare");
        return;
    };
    let steps: Vec<Turn> = tc.draw(gs::vecs(turn()).min_size(1).max_size(8));
    let mut shared = Shared::new();
    for step in &steps {
        match step {
            Turn::Run => {
                shared.add_run();
            }
            Turn::Person { place, colocate } => {
                shared.add_persons_workspace(&jj, *place, *colocate);
            }
            Turn::Sweep(standings) => {
                let main =
                    Keep::Workspace(shared.checkout.main_workspace().into());
                let owners: Vec<Owner> = shared
                    .runs
                    .iter()
                    .zip(standings.iter().chain(std::iter::repeat(&3)))
                    .filter_map(|(run, standing)| {
                        let standing = match standing {
                            0 => Standing::Kept,
                            1 => Standing::Landed,
                            2 => Standing::Discarded,
                            _ => return None,
                        };
                        Some(Owner {
                            run: run.clone(),
                            standing,
                            workspaces: vec![run.clone()],
                            keep: main.clone(),
                        })
                    })
                    .collect();
                let sweep = shared.checkout.plan_sweep(&owners).unwrap();
                shared.checkout.sweep(&sweep).unwrap();
                shared.runs.retain(|run| {
                    owners.iter().any(|owner| {
                        owner.run == *run && owner.standing == Standing::Kept
                    })
                });
            }
            Turn::Forget(at) => {
                let names: Vec<String> = shared.names().into_iter().collect();
                let name = &names[at % names.len()];
                if let Some(ws) = heiko_vcs::RunWorkspaceName::new(name) {
                    shared.checkout.forget_workspace(&ws).unwrap();
                }
                shared.runs.remove(name);
            }
        }
        shared.check(&format!("{step:?}"));
    }
    // The CLI still works in each of the person's workspaces.
    for dir in shared.persons.values() {
        shared.world.jj(&jj, dir, &["status"]);
    }
    tc.event_value("persons", shared.persons.len() as f64);
}
