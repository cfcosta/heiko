//! Check an extracted tree in isolation. Nothing here can open a live
//! registry, request a grant, write the draft or start a trigger.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use heiko_ai::files::confined::Dir;
use heiko_ui_plugin::{
    agents::{
        apps::AppId,
        authored::{Application, Entry, Files, Program},
    },
    luau::LuauPackages,
};

use super::{app_ids, modules, optional};
use crate::registry::{Package, Sandbox, apps::MAX_APPS};

#[derive(Debug)]
pub enum WorkspaceTest {
    App {
        entry: PathBuf,
        pages: usize,
        tests: usize,
    },
    Program {
        triggers: usize,
        tests: usize,
    },
}

enum Source {
    App(Files<Application>),
    Agent {
        program: Files<Program>,
        apps: BTreeMap<AppId, Files<Application>>,
    },
}

fn files<E: Entry>(dir: &Dir) -> anyhow::Result<Files<E>> {
    Files::try_from(modules::<E>(dir)?).map_err(anyhow::Error::msg)
}

impl Source {
    fn read(path: &Path) -> anyhow::Result<Self> {
        // The name supplied by a person may be the host's workspaces/milo
        // link. Resolve that choice once, never follow links inside it.
        let root = Dir::open(&path.canonicalize()?)?;
        let names = root.list()?;
        let has = |entry: &str| names.iter().any(|name| name == entry);
        if has(Application::ROOT.entry) {
            return Ok(Self::App(files(&root)?));
        }
        ensure!(
            has(Program::ROOT.entry),
            "Choose a folder containing agent.luau or app.luau"
        );
        let program = files(&root).context(Program::ROOT.entry)?;
        let mut apps = BTreeMap::new();
        if let Some(dir) = optional(root.child("apps"))? {
            let ids = app_ids(&dir)?;
            ensure!(
                ids.len() <= MAX_APPS,
                "heiko has room for {MAX_APPS} apps"
            );
            for id in ids {
                let name = id.as_str();
                let files = files(&dir.child(name)?)
                    .with_context(|| format!("apps/{name}"))?;
                apps.insert(id, files);
            }
        }
        Ok(Self::Agent { program, apps })
    }
}

/// Where heiko keeps the apps, for the home of one of its agents.
fn shared_apps(path: &Path) -> Option<PathBuf> {
    let home = path.canonicalize().ok()?;
    Some(home.parent()?.with_file_name("apps")).filter(|dir| dir.is_dir())
}

/// Test the on-disk draft with a fresh initial app state. Connections
/// are checked against an agent's actual grants only at publication.
pub async fn test_workspace(
    path: &Path,
    luau: &dyn LuauPackages,
) -> anyhow::Result<Vec<WorkspaceTest>> {
    let path = path.to_owned();
    let shared = shared_apps(&path);
    let source = tokio::task::spawn_blocking(move || {
        Source::read(&path).with_context(|| path.display().to_string())
    })
    .await??;
    let sandbox = Sandbox {
        luau,
        clock: &crate::clock::SystemClock,
    };
    let (program, apps) = match source {
        Source::App(files) => {
            let (report, _) = sandbox
                .test_app(Application::ROOT.entry.into(), files)
                .await?;
            return Ok(vec![report]);
        }
        Source::Agent { program, apps } => (program, apps),
    };
    let tested = sandbox
        .program(Package::new(program)?)
        .await
        .context(Program::ROOT.entry)?
        .stage;
    let mut results = Vec::with_capacity(apps.len() + 1);
    let mut snapshots = BTreeMap::new();
    for (id, files) in apps {
        let path = Path::new("apps")
            .join(id.as_str())
            .join(Application::ROOT.entry);
        let (report, data) = sandbox.test_app(path, files).await?;
        results.push(report);
        snapshots.insert(id, (data, ()));
    }
    let (snapshots, sandbox, shared) = (&snapshots, &sandbox, &shared);
    tested
        .probe_apps(|id| async move {
            if let Some(own) = snapshots.get(id) {
                return Ok(own.clone());
            }
            let missing = || format!("Missing apps/{id}/app.luau");
            let dir = shared.as_ref().ok_or_else(missing)?.join(id.as_str());
            let files = Dir::open(&dir)
                .map_err(anyhow::Error::from)
                .and_then(|dir| files(&dir))
                .map_err(|_| missing())?;
            let entry = Application::ROOT.entry.into();
            let (_, data) = sandbox
                .test_app(entry, files)
                .await
                .map_err(|error| format!("apps/{id}: {error:#}"))?;
            Ok((data, ()))
        })
        .await
        .context(Program::ROOT.entry)?;
    results.push(WorkspaceTest::Program {
        triggers: tested.declared.triggers.len(),
        tests: tested.tests.len(),
    });
    Ok(results)
}
