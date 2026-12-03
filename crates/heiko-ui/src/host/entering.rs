//! A run works in more than one repository of its project (ADR 0075).
//!
//! A run starts in one repository, its home, and asks before it works
//! in another: its `enter_repository` tool keeps the ask with the host
//! ([`Host::repository_asks`]) and tells the interface
//! ([`conversations::Ask::Enter`]), which shows it until the person
//! allows or refuses ([`Host::answer_repository_ask`]). Allowed,
//! the run gets a workspace of the same name in that repository
//! ([`Host::enter_repository`]), its tools reach it as
//! `@<repository>/<path>`, and the store keeps that it works there, so
//! it does again after a restart.

use heiko_agent::{
    error::ToolError,
    tool::{AgentTool, ExecutionMode, ToolCtx, ToolOutput},
};
use heiko_ui_plugin::{ENTER_REPOSITORY, EnteredRecord, RunRepos};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::*;

/// What `enter_repository` answers on a main chat, which is its
/// repository's own.
pub(super) const MAIN_KEEPS_HOME: &str = "The main chat works in its own \
    repository only: start a run for work that spans repositories.";

/// What `enter_repository` answers on a sub-agent.
pub(super) const SUB_AGENTS_KEEP_HOME: &str = "A sub-agent works in the \
    repository it was started in only: tell your caller what the other \
    repository needs.";

const DESCRIPTION: &str = "Ask the person to let this run work in another \
    repository of its project. A run works in the repository it started \
    in. Before you read or change files in another repository of the \
    project, call this and wait: the person allows or refuses. Allowed, \
    the repository's files are at `@<repository>/<path>`.";

/// A run's ask to work in another repository of its project, as the
/// interface shows it until the person answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryAsk {
    pub run: RunId,
    /// The repository it asks for, by the name it is listed under.
    pub repo: String,
    /// Why, in the run's words.
    pub reason: String,
}

/// What the person answered a [`RepositoryAsk`].
#[derive(Debug)]
pub(super) enum Answer {
    /// The run works there now.
    Allowed,
    Refused,
    /// Allowed, but the run's workspace there could not be made.
    Failed(String),
}

/// An ask waiting for the person, and where its answer goes: the tool
/// call that asked.
pub(super) struct Pending {
    pub(super) ask: RepositoryAsk,
    pub(super) done: oneshot::Sender<Answer>,
}

/// What the host keeps of a run it built: its home's workspace, which
/// takes the workspaces of the repositories it enters, and the
/// repositories its tools reach.
pub(super) struct Working {
    pub(super) home: Arc<dyn RunWorkspace>,
    pub(super) repos: RunRepos,
}

/// A run's agent as [`Host::agent_for_run`] built it.
pub(super) struct Built {
    pub(super) agent: Agent,
    /// The name of its workspace, the same in each repository.
    pub(super) workspace: String,
    pub(super) working: Working,
    /// The other repositories it works in, by name.
    pub(super) others: Vec<String>,
}

/// What [`Host::track`] keeps of a [`Built`] run once it started.
pub(super) struct Tracked {
    pub(super) workspace: String,
    pub(super) working: Working,
    pub(super) others: Vec<String>,
}

impl Built {
    pub(super) fn tracked(self) -> Tracked {
        Tracked {
            workspace: self.workspace,
            working: self.working,
            others: self.others,
        }
    }
}

/// What a run of a project with more than one repository is told before
/// its first message: where it works, and what else its project has.
/// None for a project of one repository.
pub(super) fn project_note(repos: &RunRepos) -> Option<String> {
    let all = repos.all();
    let (home, others) = all.split_first()?;
    if others.is_empty() {
        return None;
    }
    let names: Vec<String> = others
        .iter()
        .map(|other| format!("`{}`", other.repo.name))
        .collect();
    Some(format!(
        "This run works in the repository `{}`. Its project has other \
         repositories: {}. Call `{ENTER_REPOSITORY}` and wait for the \
         person's answer before you read or change files in one of them.",
        home.repo.name,
        names.join(", "),
    ))
}

/// What the run reads once it may work in `name`.
fn allowed_note(name: &str) -> String {
    format!(
        "This run works in `{name}` too now. Its files are at \
         `@{name}/<path>`: pass that where a tool takes a path or a \
         directory to run in, and `repository: \"{name}\"` to the \
         version-control tools. Commit your work there as you do here."
    )
}

/// The `enter_repository` tool: asks the person, and waits.
pub(super) struct EnterRepository {
    parameters: Value,
    how: How,
}

enum How {
    /// Asks the person, for the run whose repositories these are: the
    /// host keeps the ask in `entering`, and the interface hears of it.
    Asks {
        repos: RunRepos,
        asks: mpsc::UnboundedSender<conversations::Ask>,
        entering: Arc<Mutex<HashMap<RunId, Pending>>>,
    },
    /// Every call fails with this: a run that keeps to its home
    /// declares the tool all the same (ADR 0022).
    Refuses(&'static str),
}

fn parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "repository": {
                "type": "string",
                "description": "The repository's name, as the project lists it"
            },
            "reason": {
                "type": "string",
                "description": "Why the work needs it, as one question the person answers yes or no to"
            }
        },
        "required": ["repository", "reason"],
        "additionalProperties": false
    })
}

impl EnterRepository {
    pub(super) fn asking(
        repos: RunRepos,
        asks: mpsc::UnboundedSender<conversations::Ask>,
        entering: Arc<Mutex<HashMap<RunId, Pending>>>,
    ) -> Self {
        Self {
            parameters: parameters(),
            how: How::Asks {
                repos,
                asks,
                entering,
            },
        }
    }

    pub(super) fn refusing(refusal: &'static str) -> Self {
        Self {
            parameters: parameters(),
            how: How::Refuses(refusal),
        }
    }
}

#[async_trait]
impl AgentTool for EnterRepository {
    fn name(&self) -> &str {
        ENTER_REPOSITORY
    }

    fn description(&self) -> &str {
        DESCRIPTION
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    /// One ask at a time: the person answers each.
    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let (repos, asks, entering) = match &self.how {
            How::Asks {
                repos,
                asks,
                entering,
            } => (repos, asks, entering),
            How::Refuses(refusal) => return Err((*refusal).into()),
        };
        let text = |key: &str| {
            args.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_owned()
        };
        let (name, reason) = (text("repository"), text("reason"));
        let all = repos.all();
        let home = all.first().map(|home| home.repo.name.clone());
        let known = all.iter().find(|repo| repo.repo.name == name);
        match known {
            None => {
                let names: Vec<&str> = all
                    .iter()
                    .skip(1)
                    .map(|repo| repo.repo.name.as_str())
                    .collect();
                return Err(if names.is_empty() {
                    format!(
                        "The project has no repository `{name}`: it has \
                         this one only."
                    )
                } else {
                    format!(
                        "The project has no repository `{name}`. Its other \
                         repositories: {}.",
                        names.join(", ")
                    )
                }
                .into());
            }
            Some(_) if home.as_deref() == Some(&name) => {
                return Ok(ToolOutput::text(format!(
                    "`{name}` is the repository this run started in: its \
                     files are at plain paths."
                )));
            }
            Some(repo) if repo.dir.is_some() => {
                return Ok(ToolOutput::text(allowed_note(&name)));
            }
            Some(_) => {}
        }
        let (done, answer) = oneshot::channel();
        let ask = RepositoryAsk {
            run: ctx.run.clone(),
            repo: name.clone(),
            reason,
        };
        {
            // A run asks one thing at a time.
            let mut entering = entering.lock().expect("not poisoned");
            if entering.contains_key(&ctx.run) {
                return Err("This run already waits for the person's \
                            answer about another repository"
                    .into());
            }
            entering.insert(
                ctx.run.clone(),
                Pending {
                    ask: ask.clone(),
                    done,
                },
            );
        }
        // The interface shows it; with none, it waits all the same.
        let _ = asks.send(conversations::Ask::Enter { ask });
        let answer = tokio::select! {
            () = ctx.cancel.cancelled() => {
                entering.lock().expect("not poisoned").remove(&ctx.run);
                return Err("The run stopped before the person answered".into());
            }
            answer = answer => answer,
        };
        let details = |allowed: bool| {
            Some(json!({ "repository": name, "allowed": allowed }))
        };
        match answer {
            Ok(Answer::Allowed) => {
                let mut output = ToolOutput::text(format!(
                    "The person allowed it. {}",
                    allowed_note(&name)
                ));
                output.details = details(true);
                Ok(output)
            }
            Ok(Answer::Refused) => {
                let mut output = ToolOutput::text(format!(
                    "The person refused: this run does not work in \
                     `{name}`. Keep to {}, and do not ask for `{name}` \
                     again unless they say so.",
                    home.map_or_else(
                        || "the repository it started in".to_owned(),
                        |home| format!("`{home}`"),
                    ),
                ));
                output.details = details(false);
                Ok(output)
            }
            Ok(Answer::Failed(error)) => Err(format!(
                "The person allowed it, but heiko could not make this run's \
                 workspace in `{name}`: {error}"
            )
            .into()),
            Err(_) => Err("The ask was dropped before the person \
                           answered"
                .into()),
        }
    }
}

impl Host {
    /// The repositories of its project `run` works in beside `home`, as
    /// this session knows them or the store recorded them: those still
    /// listed.
    pub(super) async fn others_of(
        &self,
        run: &RunId,
        home: &RepoSlot,
    ) -> Vec<RepoSlot> {
        let mut names = self.session_of(run).others;
        if let Some(start) = stored_start(&self.store, &run.0).await {
            for id in start.repos.iter().skip(1) {
                if let Some(name) = self.name_of(id)
                    && !names.contains(&name)
                {
                    names.push(name);
                }
            }
        }
        names
            .iter()
            .filter(|name| **name != home.name)
            .filter_map(|name| self.slot(name))
            .collect()
    }

    /// Every repository `run` works in, its home first, by id.
    pub async fn repos_of(&self, run: &RunId) -> anyhow::Result<Vec<RepoId>> {
        let home = self.slot_of_run(run).await?;
        let others = self.others_of(run, &home).await;
        Ok(std::iter::once(home.id)
            .chain(others.into_iter().map(|other| other.id))
            .collect())
    }

    /// Lets `run` work in `repo`, another listed repository of its
    /// project, beside those it works in: it gets a workspace there of
    /// the name its own has, on that repository's trunk, the store
    /// records it, and a run going on reaches it at its tools' next
    /// call. Returns the workspace's directory. A repository the run
    /// works in already is left as it is.
    ///
    /// Refused for a main chat and a sub-agent, which keep to their
    /// repository, for a run that ended for good, and for a repository
    /// outside the run's project.
    pub async fn enter_repository(
        &self,
        run: &RunId,
        repo: &str,
    ) -> anyhow::Result<PathBuf> {
        if self.is_main(run) {
            anyhow::bail!(MAIN_KEEPS_HOME);
        }
        if self.is_sub_agent(run)
            || matches!(
                self.store.run(&run.0).await?.map(|record| record.kind),
                Some(RunKind::Subagent { .. })
            )
        {
            anyhow::bail!(SUB_AGENTS_KEEP_HOME);
        }
        self.refuse_ended(run).await?;
        let home = self.slot_of_run(run).await?;
        let other = self
            .slot(repo)
            .ok_or_else(|| anyhow::anyhow!("No repository {repo}"))?;
        let project = self.project_ctx_of(&home);
        if !project.repos.iter().any(|known| known.id == other.id) {
            anyhow::bail!(
                "{repo} is not a repository of the project {}",
                project.name
            );
        }
        let workspace = self.workspace_of(run).await?;
        let repository = other.repository().await?;
        let dir = repository.workspace_dir(&workspace);
        if other.id == home.id
            || self
                .others_of(run, &home)
                .await
                .iter()
                .any(|known| known.id == other.id)
        {
            return Ok(dir);
        }
        // Neither a sweep nor a landing there while the workspace is
        // made and the store hears of it.
        let state = self.repo_state(&other.name);
        let _starting = state.starting.lock().await;
        // The home's workspace of a run built in this session takes it:
        // its turns snapshot both from now on.
        let live = {
            let working = self.working.lock().expect("not poisoned");
            working
                .get(run)
                .map(|working| (working.home.clone(), working.repos.clone()))
        };
        match &live {
            Some((home, _)) => {
                let entered = repository
                    .run_workspace(RunSpec {
                        name: workspace.clone(),
                        kind: heiko_ui_plugin::RunKind::Chat,
                    })
                    .await?;
                home.enter(&other.id.0, &other.name, entered).await?;
            }
            // Its next start takes it; the workspace is there by then.
            None => repository.ready_workspace(&workspace).await?,
        }
        self.store
            .append_turn(
                &run.0,
                &[Entry::Plugin {
                    plugin: HOST_RECORD.to_owned(),
                    body: serde_json::to_string(&EnteredRecord {
                        entered: other.id.clone(),
                    })?,
                }],
                TurnUsage::default(),
            )
            .await?;
        self.session(run, |session| {
            if !session.others.contains(&other.name) {
                session.others.push(other.name.clone());
            }
        });
        if let Some((_, repos)) = live {
            repos.allow(&other.name, dir.clone());
        }
        Ok(dir)
    }

    /// The asks to work in another repository that wait for the person,
    /// each with its run: what an inbox lists (ADR 0075).
    pub fn repository_asks(&self) -> Vec<RepositoryAsk> {
        let mut asks: Vec<RepositoryAsk> = self
            .entering
            .lock()
            .expect("not poisoned")
            .values()
            .map(|pending| pending.ask.clone())
            .collect();
        asks.sort_by(|a, b| a.run.0.cmp(&b.run.0));
        asks
    }

    /// The person's answer to what `run` asked: allowed, the run enters
    /// the repository ([`Host::enter_repository`]); either way its tool
    /// call hears, and goes on. Returns the repository entered, or none
    /// when it was refused, could not be entered, or nothing waited.
    pub async fn answer_repository_ask(
        &self,
        run: &RunId,
        allow: bool,
    ) -> anyhow::Result<Option<RepoId>> {
        let Some(Pending { ask, done }) =
            self.entering.lock().expect("not poisoned").remove(run)
        else {
            return Ok(None);
        };
        if !allow {
            let _ = done.send(Answer::Refused);
            return Ok(None);
        }
        match self.enter_repository(run, &ask.repo).await {
            Ok(_) => {
                let _ = done.send(Answer::Allowed);
                Ok(self.slot(&ask.repo).map(|slot| slot.id))
            }
            Err(error) => {
                let _ = done.send(Answer::Failed(format!("{error:#}")));
                Err(error)
            }
        }
    }
}
