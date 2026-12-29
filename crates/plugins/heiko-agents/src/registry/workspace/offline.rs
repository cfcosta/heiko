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

use super::{modules, optional};
use crate::registry::{
    Package,
    PollSource,
    Rule,
    Sandbox,
    apps::MAX_APPS,
    rejected,
};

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
        match (has(Program::ROOT.entry), has(Application::ROOT.entry)) {
            (false, true) => return Ok(Self::App(files(&root)?)),
            (true, false) => {}
            (true, true) => anyhow::bail!(
                "Keep app.luau inside apps/<name>/, separate from agent.luau"
            ),
            (false, false) => anyhow::bail!(
                "Choose a folder containing agent.luau or app.luau"
            ),
        }
        let program = files(&root).context(Program::ROOT.entry)?;
        let mut apps = BTreeMap::new();
        if let Some(dir) = optional(root.child("apps"))? {
            for (name, is_dir) in dir.entries()? {
                if !is_dir || name.starts_with('.') {
                    continue;
                }
                ensure!(
                    apps.len() < MAX_APPS,
                    "Use at most {MAX_APPS} apps per agent"
                );
                let id = AppId::try_from(name.clone())
                    .map_err(anyhow::Error::msg)
                    .with_context(|| format!("apps/{name}"))?;
                let files = files(&dir.child(&name)?)
                    .with_context(|| format!("apps/{name}"))?;
                apps.insert(id, files);
            }
        }
        Ok(Self::Agent { program, apps })
    }
}

/// Test the on-disk draft with a fresh initial app state. Connections
/// are checked against an agent's actual grants only at publication.
pub async fn test_workspace(
    path: &Path,
    luau: &dyn LuauPackages,
) -> anyhow::Result<Vec<WorkspaceTest>> {
    let path = path.to_owned();
    let source = tokio::task::spawn_blocking(move || {
        Source::read(&path).with_context(|| path.display().to_string())
    })
    .await??;
    let sandbox = Sandbox {
        luau,
        clock: &crate::clock::SystemClock,
    };
    let app = |entry: PathBuf, files| async move {
        let (pages, tests) = sandbox
            .test_app(files)
            .await
            .with_context(|| entry.display().to_string())?;
        anyhow::Ok(WorkspaceTest::App {
            entry,
            pages,
            tests,
        })
    };
    let (program, apps) = match source {
        Source::App(files) => {
            return Ok(vec![app(Application::ROOT.entry.into(), files).await?]);
        }
        Source::Agent { program, apps } => (program, apps),
    };
    let tested = sandbox
        .program(Package::new(program)?)
        .await
        .map_err(rejected)
        .context(Program::ROOT.entry)?
        .stage;
    for trigger in &tested.declared.triggers {
        if let Rule::Poll(poll) = &trigger.kind
            && let PollSource::App(id) = &poll.poll
        {
            ensure!(
                apps.contains_key(id),
                "agent.luau: trigger '{}' needs apps/{}/app.luau",
                trigger.name,
                id.as_str()
            );
        }
    }
    let mut results = Vec::with_capacity(apps.len() + 1);
    for (id, files) in apps {
        let path = Path::new("apps")
            .join(id.as_str())
            .join(Application::ROOT.entry);
        results.push(app(path, files).await?);
    }
    results.push(WorkspaceTest::Program {
        triggers: tested.declared.triggers.len(),
        tests: tested.tests.len(),
    });
    Ok(results)
}
