//! heiko-tools' host half (ADR 0030).

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use anyhow::Context as _;
use heiko_agent::plugin::Plugin;
use heiko_artifacts::{Artifact, Bytes, Encoding, Quotas};
use heiko_tools::{
    ToolsUi,
    artifact_grant::{
        ArtifactGrants,
        ArtifactRecord,
        SERVICE as ARTIFACT_GRANTS,
        fold_grants,
    },
    ui::{Action, ActionReply, NAME},
};
use heiko_ui_plugin::{
    AgentRepo,
    HostCx,
    HostHalf,
    PluginHost,
    PluginInfo,
    Prompt,
    Provide,
    RepoCtx,
    RunCommands,
    RunCtx,
    RunKind,
    RunRepos,
    RunWake,
    WorkspaceDir,
};
use serde_json::Value;

use crate::artifact_prune::NoHome;
#[cfg(unix)]
use crate::{
    exec::{Ended, Processes},
    path::Root,
    plugin::{CodingTools, Tool},
    secrets::SecretStore,
};

/// heiko-tools on the host.
#[derive(Debug, Clone, Copy, Default)]
pub struct ToolsHost;

/// What heiko-tools keeps on the host: the commands each workspace's runs
/// started and left running, by directory, which outlive a turn and end
/// as the workspace closes; and heiko's configuration directory, where an
/// agent's secrets are.
pub struct Tools {
    #[cfg(unix)]
    processes: Mutex<HashMap<PathBuf, Processes>>,
    config: Option<PathBuf>,
    cx: HostCx,
}

impl Drop for Tools {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            for processes in std::mem::take(
                &mut *self.processes.lock().unwrap_or_else(|e| e.into_inner()),
            )
            .into_values()
            {
                processes.terminate_all();
            }
        }
    }
}

impl PluginHost for Tools {
    async fn new(cx: &HostCx) -> anyhow::Result<Self> {
        Ok(Self {
            #[cfg(unix)]
            processes: Mutex::default(),
            config: cx.config_dir().map(Path::to_owned),
            cx: cx.clone(),
        })
    }
}

/// What heiko-tools adds to every run's instructions.
const INSTRUCTIONS: &str =
    "Use the tools to read and change files and to run commands.";

impl HostHalf for ToolsHost {
    type Plugin = ToolsUi;
    type Host = Tools;

    /// None here: the tools are the run's ([`Self::run_tools`]).
    async fn agent_plugins(
        &self,
        _host: &Tools,
        _run: &RunCtx,
        _settings: &(),
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        Ok(Vec::new())
    }

    /// The coding tools on the run's workspace, with its commands left
    /// running there, its repository's artifacts, how its commands start
    /// ([`RunCommands`]), and `http` for an agent's run (ADR 0037). A
    /// command left running that ends wakes the run that asked to be
    /// told ([`RunWake`]); a sub-agent has none, as it ends and lands.
    #[cfg(unix)]
    async fn run_tools(
        &self,
        host: &Tools,
        run: &RunCtx,
        _settings: &(),
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        let Some(WorkspaceDir(dir)) = run.services.get::<WorkspaceDir>() else {
            return Ok(Vec::new());
        };
        // heiko's directory for the repository, not the checkout's root: a
        // local repository's is the person's folder.
        let artifacts_dir = run.home().dir.join("artifacts");
        let artifacts = tokio::task::spawn_blocking(move || {
            Bytes::new(artifacts_dir, Quotas::default())
        })
        .await
        .map_err(anyhow::Error::from)??;
        // The commands it leaves running stay for its next turn.
        let running = host
            .processes
            .lock()
            .expect("not poisoned")
            .entry(dir.clone())
            .or_default()
            .clone();
        // Its project's other repositories are reached from the same
        // root (`path`), once the person allowed it in; an agent's
        // sandbox has none.
        let root = if run.services.get::<AgentRepo>().is_some() {
            Root::confined(dir.clone())
        } else {
            match run.services.get::<RunRepos>() {
                Some(repos) => Root::new(dir.clone()).with_repos(repos.clone()),
                None => Root::new(dir.clone()),
            }
        };
        let tools = CodingTools::new(root)
            .with_artifacts(artifacts)
            .with_processes(running);
        let tools = match run.services.get::<RunWake>() {
            Some(wake) => {
                let wake = wake.clone();
                tools.with_notifier(Arc::new(move |ended| {
                    // The call's row says the end: the note is the
                    // model's alone.
                    let later = later_end(&ended);
                    if ended.reported {
                        wake.ended(later);
                    } else {
                        wake.wake_ended(ended_note(&ended), later);
                    }
                }))
            }
            None => tools,
        };
        let tools = match run.services.get::<RunCommands>() {
            Some(RunCommands::Through(launcher)) => {
                tools.with_launcher(launcher.clone())
            }
            Some(RunCommands::Off) => {
                tools.without(Tool::ExecCommand).without(Tool::WriteStdin)
            }
            Some(RunCommands::Direct) | None => tools,
        };
        // An agent's runs reach the network with `http`, its keys named
        // from its own secret store (ADR 0037); no other run does.
        let tools = match (run.services.get::<AgentRepo>(), &host.config) {
            (Some(AgentRepo), Some(config)) => {
                tools.with_http(SecretStore::of_agent(config, &run.home().name))
            }
            _ => tools,
        };
        Ok(vec![Box::new(tools)])
    }

    /// Ends the commands left running in the workspace at `dir`.
    #[cfg(unix)]
    async fn workspace_closed(
        &self,
        host: &Tools,
        _repo: &RepoCtx,
        dir: &Path,
    ) {
        let ended = host.processes.lock().expect("not poisoned").remove(dir);
        if let Some(processes) = ended {
            processes.terminate_all();
        }
    }

    fn prompt(&self, _host: &Tools, _kind: RunKind, _settings: &()) -> Prompt {
        Prompt {
            instructions: Some(INSTRUCTIONS.to_owned()),
            context: None,
        }
    }

    fn provide(&self, host: &Tools, services: &mut Provide<'_>) {
        let cx = host.cx.clone();
        services.offer(
            ARTIFACT_GRANTS,
            ArtifactGrants::new(move |run, grant| {
                let cx = cx.clone();
                async move {
                    let body = serde_json::to_value(
                        ArtifactRecord::ArtifactGrant(grant),
                    )?;
                    cx.publish(&run, &body).await
                }
            }),
        );
    }

    async fn catalog(
        &self,
        _host: &Tools,
        _cx: &HostCx,
        _settings: &(),
    ) -> PluginInfo {
        PluginInfo {
            description:
                "read, exec_command, write_stdin, edit, write, grep, find \
                          and ls on the run's workspace"
                    .into(),
            page: None,
            ..Default::default()
        }
    }

    async fn act(
        &self,
        _host: &Tools,
        action: Value,
        cx: &HostCx,
    ) -> anyhow::Result<Option<Value>> {
        let Action::Read {
            run,
            id,
            offset,
            encoding,
        } = serde_json::from_value(action)?;
        let read = async {
            let encoding = match encoding.as_str() {
                "utf8" => Encoding::Utf8,
                "base64" => Encoding::Base64,
                _ => anyhow::bail!("unsupported encoding"),
            };
            let starts = cx
                .store
                .plugin_entries(&run.0, heiko_ui_plugin::HOST_RECORD)
                .await?;
            // Its artifacts are kept in its home, whichever other
            // repositories it entered since.
            let home = match crate::artifact_prune::home_of(
                starts.iter().map(|(_, body)| body.as_str()),
            ) {
                Ok(home) => home,
                Err(NoHome::Missing) => anyhow::bail!("run has no repository"),
                Err(NoHome::Malformed(error)) => return Err(error.into()),
                Err(NoHome::Ambiguous) => anyhow::bail!("ambiguous repository"),
            };
            let repo = cx
                .repos
                .iter()
                .find(|repo| repo.id == home)
                .context("repository unavailable")?;
            let records: Vec<Value> = cx
                .store
                .records(&run.0, NAME)
                .await?
                .into_iter()
                .map(|body| serde_json::from_str(&body))
                .collect::<Result<_, _>>()?;
            let grants = fold_grants(&records).map_err(anyhow::Error::msg)?;
            let grant = grants
                .get(&id)
                .context("artifact is not granted to this run")?;
            let artifact: Artifact =
                serde_json::from_value(serde_json::to_value(&grant.artifact)?)?;
            // Files: read off the async workers (ADR 0028).
            let dir = repo.dir.join("artifacts");
            let range = tokio::task::spawn_blocking(move || {
                Bytes::new(dir, Quotas::default())?.read_range(
                    &artifact,
                    offset,
                    1024,
                    encoding,
                    &tokio_util::sync::CancellationToken::new(),
                )
            })
            .await??;
            Ok::<_, anyhow::Error>(serde_json::to_value(range)?)
        }
        .await;
        Ok(Some(serde_json::to_value(match read {
            Ok(range) => ActionReply {
                id,
                range: Some(range),
                error: None,
            },
            Err(error) => ActionReply {
                id,
                range: None,
                error: Some(error.to_string()),
            },
        })?))
    }
}

/// A background command's end, as the row of the call that started it
/// reads it: its terminal's details as a finished call's
/// (`heiko_tools::ui`, `exec::DETAILS_KEY`).
#[cfg(unix)]
fn later_end(ended: &Ended) -> heiko_ui_plugin::LaterEnd {
    heiko_ui_plugin::LaterEnd {
        call: ended.call.clone(),
        details: serde_json::json!({ crate::exec::DETAILS_KEY: {
            "status": "exited",
            "exitCode": ended.code,
            "elapsedMs": ended.elapsed_ms,
            "process": ended.process,
        }}),
    }
}

/// What a background command's end tells the run that asked to be told.
#[cfg(unix)]
fn ended_note(ended: &Ended) -> String {
    let how = if ended.code == 0 {
        "exited with code 0".to_owned()
    } else {
        format!("exited with code {}", ended.code)
    };
    format!(
        "Process {} (`{}`) {how}. write_stdin with process_id {} reads \
         its output.",
        ended.process, ended.command, ended.process
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn ended(process: i32, code: i32) -> Ended {
        Ended {
            process,
            command: "nix build .#heiko".into(),
            code,
            call: format!("call_{process}"),
            elapsed_ms: 12_400,
            reported: false,
        }
    }

    /// What the model reads of a background command's end is the note it
    /// always read, word for word: folding the end into the call's row
    /// changes only what interfaces draw.
    #[test]
    fn the_model_reads_the_same_note() {
        assert_eq!(
            ended_note(&ended(3, 0)),
            "Process 3 (`nix build .#heiko`) exited with code 0. write_stdin \
             with process_id 3 reads its output."
        );
        assert_eq!(
            ended_note(&ended(5, 1)),
            "Process 5 (`nix build .#heiko`) exited with code 1. write_stdin \
             with process_id 5 reads its output."
        );
    }

    /// The end goes to the call that started the process, as its
    /// terminal's details: exited, with its code, how long it ran and
    /// its process.
    #[test]
    fn the_end_belongs_to_the_call_that_started_it() {
        let later = later_end(&ended(5, 1));
        assert_eq!(later.call, "call_5");
        assert_eq!(
            later.details,
            serde_json::json!({"term": {"status": "exited", "exitCode": 1,
                "elapsedMs": 12_400, "process": 5}})
        );
    }
}
