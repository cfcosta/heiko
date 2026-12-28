//! `t.loop` (ADR 0053): a package's plugin in a real agent loop, from its
//! tests. The test gives the run as data, its `spec`; the host runs it
//! with a scripted model, the fake tools and the decider the spec names, the
//! run's workspace and blobs in a folder of its own, an in-memory store
//! and real time, and gives back what the run came to for the test's
//! check, with the workspace as written and the blobs its state names.
//!
//! The spec:
//!
//! - `prompt`: the task; `steer`: a message, or a list, steered in as it
//!   starts; `model`: the turns, over the run and its steps, each a part
//!   or a list of them, a part `{ text }`, `{ thinking }`,
//!   `{ tool, args }`, `{ usage = { input, output } }`, `{ cost = usd }`,
//!   `{ delay = ms }`, `{ error = { code, message } }`,
//!   `{ failure = { message, class } }` (`retryable`, `context_overflow`
//!   or `fatal`) or `{ stop = "length" }`; `name`: the run's model, `m`
//!   unless given.
//! - `settings`: over the plugin's defaults; `project` of the
//!   run (a stable owner, `personal` by default, working in the one
//!   repository `test`, whose path is the workspace); `reasoning`
//!   (`"high"` …), `clock` (the time every message is stamped with) and
//!   `retry = { max_attempts }` of the agent.
//! - `plugins`: others of heiko's own after this one, each
//!   `{ name, settings }`.
//! - `files`: the workspace, a path to its text, `{ base64 }` or
//!   `{ png = { width, height } }`; `skills`: the person's skills folder,
//!   as the host has it, written the same way.
//! - `tools`: fake tools beside the plugin's, a name to what it answers:
//!   a text, or a list taken in order, the last kept; `{ error }` fails.
//!   In a text, `{name}` is the call's argument `name`, and `{x*name}` is
//!   `x` that many times.
//! - `decide`: a fake decider, `{ error = 503 }` failing every request, or rules
//!   answering each question by the first that matches: `id` a prefix of
//!   the question's id, `has` a text in what the request's state holds
//!   of it (the object there whose `id` is the question's), then `predicate`,
//!   `choice` (with `probabilities`) or `score`.
//! - `data` and `repository`: what heiko's data folder and its folder for
//!   the run's home repository hold as the run starts (`uses.files`' `data`
//!   and `repository`), written as `files` is; `commits`: the commit a
//!   turn leaves, `{ turn, change, paths }` each, which `turn_end` is
//!   given (ADR 0050, gap L).
//! - `steps`: operations after the first run. `{kind = "fresh", prompt}`
//!   starts another session in the same stores. `{kind = "resume", prompt}`
//!   continues the last session. Both can include `steer` and `commits`.
//!   `{kind = "compact"}` compacts the finished session at idle.
//!
//! What a run came to: `results` (each call's `text` and `error`),
//! `outcome` (`run`, `text`, `stop`, `usage`, `request`: the last
//! request's settings), `error`, `events`, `state` (the plugin's last),
//! `rewrites` (the context's, by plugin), `logs`, `charged` (what the
//! plugins were charged), `record` (the store's: `status`, `turns`,
//! tokens, `cost_usd`), `transcript` (each entry: a `message` with its
//! `role`, a `context` rewrite with its `plugin`, `body` and `trigger`,
//! or a `plugin` record) and `archive` (each archived file's `text` and
//! `mode`). An idle step gives `compacted` (`plugin`, `tokens_before`,
//! `tokens_after`), `before` and `record`, `transcript`, `rewrites`,
//! `state` and `logs`. The first run's also has `steps` (each step's),
//! `requests` (each request's `settings`, its fields, and its
//! `messages`), `most_at_once` (the most responses going on at once),
//! `decide` (what the decider was asked), `workspace` and `blobs`, and `data` and
//! `repository`: each file of those folders as the loop left them, its
//! path to its text.

use std::{
    collections::BTreeMap,
    io::Cursor,
    path::Path,
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use base64::Engine as _;
use futures_util::StreamExt;
use heiko_agent::{
    agent::{Agent, Outcome},
    error::ToolError,
    event::RunEvent,
    tool::{AgentTool, ToolCtx, ToolOutput},
};
use heiko_ai::message::StopReason;
use heiko_decide::{Answer, DecideError, fake::FakeDecider};
use heiko_scripted::{ScriptedModel, TurnBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    agent::{Active, LuauPlugins},
    runtime::{Files, load},
};

mod spec;
use spec::{Commit, Script, Step};

/// The most a loop runs: real time, model turns and every hook.
pub const LOOP_LIMIT: Duration = Duration::from_secs(60);

fn to_value<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("infallible serialization")
}

#[derive(Serialize)]
struct LoopResult {
    #[serde(flatten)]
    run: AccountResult,
    steps: Vec<StepResult>,
    requests: Vec<RequestRecord>,
    most_at_once: usize,
    decide: Vec<DecideAsked>,
    project: heiko_ui_plugin::OwnerId,
    workspace: BTreeMap<String, String>,
    blobs: BTreeMap<String, String>,
    data: BTreeMap<String, String>,
    repository: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    store: Option<BTreeMap<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    app_store: Option<BTreeMap<String, Value>>,
}

struct AllOutput {
    run: AccountResult,
    steps: Vec<StepResult>,
    requests: Vec<RequestRecord>,
    most_at_once: usize,
    decide: Vec<DecideAsked>,
    project: heiko_ui_plugin::OwnerId,
}

#[derive(Serialize)]
#[serde(untagged)]
enum StepResult {
    Run(Box<AccountResult>),
    Compact(Box<CompactResult>),
}

#[derive(Serialize)]
struct AccountResult {
    results: Vec<ToolCallResult>,
    charged: f64,
    events: Vec<RunEvent>,
    state: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    rewrites: Option<Vec<RewriteEntry>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    logs: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    record: Option<Option<RunRecordSummary>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transcript: Option<Vec<TranscriptEntry>>,
    error: Option<String>,
    outcome: RunOutcome,
}

#[derive(Serialize)]
#[serde(untagged)]
enum RunOutcome {
    Ok(Box<OutcomeSummary>),
    Err { error: String },
}

#[derive(Serialize)]
struct OutcomeSummary {
    run: String,
    text: String,
    stop: heiko_agent::event::StopReason,
    usage: heiko_ai::message::Usage,
    request: RequestSettings,
}

#[derive(Serialize)]
struct ToolCallResult {
    text: String,
    error: bool,
}

#[derive(Serialize)]
struct CompactedSummary {
    plugin: String,
    tokens_before: u64,
    tokens_after: u64,
}

#[derive(Serialize)]
struct CompactResult {
    compacted: Option<CompactedSummary>,
    error: Option<String>,
    before: Option<RunRecordSummary>,
    record: Option<RunRecordSummary>,
    transcript: Vec<TranscriptEntry>,
    rewrites: Vec<RewriteEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<Value>,
    logs: Vec<String>,
}

#[derive(Serialize)]
struct RunRecordSummary {
    status: &'static str,
    turns: u32,
    input_tokens: i64,
    output_tokens: i64,
    cost_usd: f64,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum TranscriptEntry {
    Context {
        plugin: String,
        body: Value,
        trigger: heiko_store::Trigger,
    },
    Message {
        role: &'static str,
        message: heiko_ai::message::Message,
    },
}

#[derive(Clone, Serialize)]
struct RequestSettings {
    model: String,
    instructions: Option<String>,
    reasoning: Option<heiko_ai::responses::request::ReasoningEffort>,
    text_format: Option<Value>,
    max_output_tokens: Option<u32>,
    tools: Vec<String>,
}

#[derive(Serialize)]
struct RequestRecord {
    #[serde(flatten)]
    flat: RequestSettings,
    settings: RequestSettings,
    messages: Vec<heiko_ai::message::Message>,
}

#[derive(Default, Deserialize, Serialize)]
struct RewriteEntry {
    #[serde(default)]
    plugin: Value,
    #[serde(default)]
    details: Value,
}

struct StoredRun {
    rewrites: Vec<RewriteEntry>,
    state: Option<Value>,
    logs: Vec<String>,
}

#[derive(Deserialize)]
struct BlobRef {
    id: String,
    #[serde(rename = "digest")]
    _digest: String,
    #[serde(rename = "size_bytes")]
    _size_bytes: u64,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WorkspaceFile {
    Text(String),
    Base64 { base64: String },
    Png { png: PngSpec },
}

fn default_one() -> u32 {
    1
}

#[derive(Deserialize)]
struct PngSpec {
    #[serde(default = "default_one")]
    width: u32,
    #[serde(default = "default_one")]
    height: u32,
}

#[derive(Deserialize)]
struct ModelPart {
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    tool: Option<String>,
    #[serde(default)]
    args: Option<serde_json::Map<String, Value>>,
    #[serde(default)]
    usage: Option<ModelUsage>,
    #[serde(default)]
    cost: Option<f64>,
    #[serde(default)]
    delay: Option<u64>,
    #[serde(default)]
    failure: Option<ModelFailure>,
    #[serde(default)]
    error: Option<ModelError>,
    #[serde(default)]
    stop: Option<String>,
}

#[derive(Deserialize)]
struct ModelUsage {
    #[serde(default)]
    input: u64,
    #[serde(default)]
    output: u64,
}

#[derive(Deserialize)]
struct ModelFailure {
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    class: Option<String>,
}

#[derive(Deserialize)]
struct ModelError {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum DecideSpec {
    Rules(Vec<DecideRule>),
    Config {
        #[serde(default)]
        error: Option<u64>,
        #[serde(default)]
        rules: Vec<DecideRule>,
    },
}

#[derive(Clone, Deserialize)]
struct DecideRule {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    has: Option<String>,
    #[serde(default)]
    choice: Option<String>,
    #[serde(default)]
    score: Option<f64>,
    #[serde(default)]
    predicate: Option<f64>,
    #[serde(default)]
    probabilities: BTreeMap<String, f64>,
    #[serde(default)]
    confidence: Option<f64>,
}

#[derive(Serialize)]
struct DecideAsked {
    questions: Vec<String>,
    state: Value,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum FakeAnswer {
    Text(String),
    Error { error: String },
    Other(Value),
}

#[derive(Deserialize)]
struct PluginReportBody {
    plugin: String,
    #[serde(default)]
    state: Option<Value>,
}

/// Runs `spec` with the package `files`, loaded anew: what the run came to,
/// for the test's check.
pub async fn run(files: &Files, spec: &Value) -> Result<Value, String> {
    let mut spec = <Script as serde::Deserialize>::deserialize(spec)
        .map_err(|error| format!("invalid loop script: {error}"))?;
    let name = files.manifest.name.clone();
    let loaded = load(&name, files.clone())
        .await
        .map_err(|error| format!("{name} does not load: {error}"))?;
    let mut others = Vec::new();
    for other in std::mem::take(&mut spec.plugins) {
        let other_name = other.name;
        let name_for_load = other_name.clone();
        let files = tokio::task::spawn_blocking(move || {
            crate::built_in::files(&name_for_load)
        })
        .await
        .map_err(|error| error.to_string())??;
        let loaded = load(&other_name, files)
            .await
            .map_err(|error| format!("{other_name} does not load: {error}"))?;
        others.push((loaded, other.settings));
    }
    let spec_files = std::mem::take(&mut spec.files);
    let spec_skills = spec.skills.clone();
    let spec_data = std::mem::take(&mut spec.data);
    let spec_repository = std::mem::take(&mut spec.repository);
    let (dir, written) = tokio::task::spawn_blocking(move || {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let written = workspace(&dir.path().join("work"), &spec_files)?;
        if spec_skills.is_object() {
            workspace(&dir.path().join("skills"), &spec_skills)?;
        }
        workspace(&dir.path().join("data"), &spec_data)?;
        workspace(&dir.path().join("repository"), &spec_repository)?;
        Ok::<_, String>((dir, written))
    })
    .await
    .map_err(|error| error.to_string())??;
    let llm = model(&spec.model)?;
    let stores = Arc::new(crate::store::Stores::at(dir.path().join("stores")));
    let searches = Arc::new(crate::search::SearchIndexes::in_memory());
    let owner = spec
        .agent
        .take()
        .map_or(heiko_ui_plugin::agents::SessionOwner::Personal, Into::into);
    let project = owner.id();
    let run = heiko_ui_plugin::RunCtx::new(
        owner,
        spec.name.as_deref().unwrap_or("m"),
    );
    let looped = Looped {
        name: name.clone(),
        loaded,
        others,
        dir: dir.path().to_owned(),
        stores: stores.clone(),
        searches,
        counted: Counted::new(llm.clone()),
        llm,
        decide: spec.decide.as_ref().map(Rules::new).transpose()?,
        run,
        spec,
    };
    let ran = tokio::spawn(async move {
        let store = heiko_store_sqlite::memory()
            .await
            .map_err(|error| error.to_string())?;
        looped.all(&store).await
    });
    struct AbortOnDrop(Option<tokio::task::AbortHandle>);
    impl Drop for AbortOnDrop {
        fn drop(&mut self) {
            if let Some(handle) = self.0.take() {
                handle.abort();
            }
        }
    }
    let mut abort_guard = AbortOnDrop(Some(ran.abort_handle()));
    let all = match tokio::time::timeout(LOOP_LIMIT, ran).await {
        Ok(joined) => {
            abort_guard.0 = None;
            joined.map_err(|error| error.to_string())??
        }
        Err(_) => {
            drop(abort_guard);
            return Err(format!(
                "the loop ran past its {} s",
                LOOP_LIMIT.as_secs()
            ));
        }
    };
    let blobs_dir =
        crate::files::blobs_dir(&dir.path().join("blobs"), &name, project)?;
    let blobs = read_back(&blobs_dir, &all.run.state).await;
    let data_dir = dir.path().join("data");
    let repo_dir = dir.path().join("repository");
    let (data, repository) =
        tokio::task::spawn_blocking(move || (tree(&data_dir), tree(&repo_dir)))
            .await
            .map_err(|error| error.to_string())?;
    let store = match stores.of(&name, project).await {
        Ok(project_kv) => project_kv.everything().await.ok(),
        Err(_) => None,
    };
    let app_store = match stores.of(&name, crate::Scope::App).await {
        Ok(app_kv) => app_kv.everything().await.ok(),
        Err(_) => None,
    };
    Ok(to_value(&LoopResult {
        run: all.run,
        steps: all.steps,
        requests: all.requests,
        most_at_once: all.most_at_once,
        decide: all.decide,
        project: all.project,
        workspace: written,
        blobs,
        data,
        repository,
        store,
        app_store,
    }))
}

/// One loop's run and the steps that follow it, on one scripted model,
/// one fake decider and one folder.
struct Looped {
    name: String,
    loaded: crate::runtime::Loaded,
    /// Other plugins of heiko's own, after this one, with their settings.
    others: Vec<(crate::runtime::Loaded, Value)>,
    dir: std::path::PathBuf,
    stores: Arc<crate::store::Stores>,
    searches: Arc<crate::search::SearchIndexes>,
    llm: ScriptedModel,
    /// `llm`, counting the responses going on at once.
    counted: Counted,
    decide: Option<Rules>,
    run: heiko_ui_plugin::RunCtx,
    spec: Script,
}

impl Looped {
    async fn all(
        self,
        store: &heiko_store::Store,
    ) -> Result<AllOutput, String> {
        let agent = self.agent(&self.spec.commits);
        let run =
            agent.start(self.spec.prompt.as_deref().unwrap_or("Go."), store);
        self.spec.steer.apply(&run);
        let (first, mut last) = self.account(run, store).await;
        let mut steps = Vec::new();
        for step in &self.spec.steps {
            let (run, input) = match step {
                Step::Fresh(input) => (
                    self.agent(&input.commits)
                        .start(input.prompt.as_str(), store),
                    input,
                ),
                Step::Resume(input) => {
                    let prior =
                        last.as_ref().ok_or("cannot resume a failed run")?;
                    let run = self
                        .agent(&input.commits)
                        .resume(&prior.run)
                        .start(input.prompt.as_str(), store);
                    (run, input)
                }
                Step::Compact {} => {
                    let prior =
                        last.as_ref().ok_or("cannot compact a failed run")?;
                    steps.push(StepResult::Compact(Box::new(
                        self.compact(prior, store).await,
                    )));
                    continue;
                }
            };
            input.steer.apply(&run);
            let (result, next) = self.account(run, store).await;
            steps.push(StepResult::Run(Box::new(result)));
            last = next;
        }
        Ok(AllOutput {
            run: first,
            steps,
            requests: requests(&self.llm),
            most_at_once: self.counted.most(),
            decide: self.decide.as_ref().map_or_else(Vec::new, Rules::asked),
            project: self.run.owner.id(),
        })
    }

    async fn compact(
        &self,
        last: &Outcome,
        store: &heiko_store::Store,
    ) -> CompactResult {
        let id = &last.run;
        let before = record(store, &id.0).await;
        let compacted = self
            .agent(&[])
            .resume(id)
            .compact_idle(
                last.request.clone(),
                store,
                None,
                tokio_util::sync::CancellationToken::new(),
            )
            .await;
        let (compacted_summary, error) = match compacted {
            Ok(Some(done)) => (
                Some(CompactedSummary {
                    plugin: done.plugin.to_string(),
                    tokens_before: done.tokens_before,
                    tokens_after: done.tokens_after,
                }),
                None,
            ),
            Ok(None) => (None, None),
            Err(error) => (None, Some(error.to_string())),
        };
        let stored = stored(&self.name, store, &id.0).await;
        CompactResult {
            compacted: compacted_summary,
            error,
            before,
            record: record(store, &id.0).await,
            transcript: transcript(store, &id.0).await,
            rewrites: stored.rewrites,
            state: stored.state,
            logs: stored.logs,
        }
    }

    /// The agent: the plugin with `settings` over its defaults, and the
    /// other plugins after it; the fake tools, Decider, the spec's reasoning,
    /// clock and retries, each a millisecond apart.
    fn agent(&self, commits: &[Commit]) -> Agent {
        let over = |loaded: &crate::runtime::Loaded, given: &Value| {
            let mut settings = loaded.declaration.default_settings();
            for (key, value) in given.as_object().into_iter().flatten() {
                settings[key] = value.clone();
            }
            Active {
                loaded: loaded.clone(),
                settings,
            }
        };
        let mut active = vec![over(&self.loaded, &self.spec.settings)];
        active.extend(
            self.others
                .iter()
                .map(|(loaded, given)| over(loaded, given)),
        );
        let plugins = LuauPlugins::new(
            active,
            &self.run,
            crate::agent::Bindings {
                decide: self.decide.as_ref().map(|decide| {
                    Arc::new(decide.fake.clone())
                        as Arc<dyn heiko_decide::Decider>
                }),
                stores: Some(self.stores.clone()),
                searches: Some(self.searches.clone()),
                folders: crate::files::Folders {
                    workspace: Some(self.dir.join("work")),
                    blobs_root: Some(self.dir.join("blobs")),
                    skills: self
                        .spec
                        .skills
                        .is_object()
                        .then(|| self.dir.join("skills")),
                    repository: Some(self.dir.join("repository")),
                    data: Some(self.dir.join("data")),
                    ..Default::default()
                },
                dispatch: None,
            },
        );
        // The turns' commits, told before the plugins hear a turn end, as
        // the run's workspace tells them.
        let commits = Commits {
            plugins: plugins.clone(),
            commits: commits.to_vec(),
        };
        let agent = Agent::new(self.counted.clone()).plugin(commits);
        let mut agent =
            agent.plugin(plugins).retry(heiko_ai::retry::RetryPolicy {
                base: Duration::from_millis(1),
                max_attempts: self.spec.retry.as_ref().map_or(
                    heiko_ai::retry::RetryPolicy::default().max_attempts,
                    |retry| retry.max_attempts,
                ),
                ..heiko_ai::retry::RetryPolicy::default()
            });
        if let Some(effort) = self.spec.reasoning {
            agent = agent.reasoning(effort);
        }
        if let Some(at) = self.spec.clock {
            agent = agent.clock(Arc::new(move || at));
        }
        for (tool, answers) in &self.spec.tools {
            agent = agent.tool(Fake::new(tool, answers));
        }
        agent
    }

    /// What `run` came to, read from its events and the store, and where
    /// the step after it starts.
    async fn account(
        &self,
        mut run: heiko_agent::agent::Run,
        store: &heiko_store::Store,
    ) -> (AccountResult, Option<Outcome>) {
        let events: Vec<RunEvent> = run.events().collect().await;
        let (results, charged, mut state) = came_to(&self.name, &events);
        match run.outcome().await {
            Ok(outcome) => {
                let id = &outcome.run.0;
                let stored = stored(&self.name, store, id).await;
                if let Some(kept) = stored.state {
                    state = kept;
                }
                let result = AccountResult {
                    results,
                    charged,
                    events,
                    state,
                    rewrites: Some(stored.rewrites),
                    logs: Some(stored.logs),
                    record: Some(record(store, id).await),
                    transcript: Some(transcript(store, id).await),
                    error: None,
                    outcome: RunOutcome::Ok(Box::new(OutcomeSummary {
                        run: id.to_string(),
                        text: outcome.text.clone(),
                        stop: outcome.stop.clone(),
                        usage: outcome.usage.clone(),
                        request: settings(&outcome.request),
                    })),
                };
                (result, Some(outcome))
            }
            Err(error) => {
                let error_text = error.to_string();
                let result = AccountResult {
                    results,
                    charged,
                    events,
                    state,
                    rewrites: None,
                    logs: None,
                    record: None,
                    transcript: None,
                    error: Some(error_text.clone()),
                    outcome: RunOutcome::Err { error: error_text },
                };
                (result, None)
            }
        }
    }
}

/// The store's record of the run `id`: its status, turns, tokens and cost.
async fn record(
    store: &heiko_store::Store,
    id: &str,
) -> Option<RunRecordSummary> {
    match store.run(id).await {
        Ok(Some(record)) => Some(RunRecordSummary {
            status: match record.completion {
                Some(heiko_store::Completion::Done { .. }) => "done",
                Some(heiko_store::Completion::Failed { .. }) => "failed",
                Some(heiko_store::Completion::Cancelled { .. }) => "cancelled",
                Some(heiko_store::Completion::Limit { .. }) => "limit",
                Some(heiko_store::Completion::Interrupted {}) => "interrupted",
                None => "running",
            },
            turns: record.turns,
            input_tokens: record.input_tokens,
            output_tokens: record.output_tokens,
            cost_usd: record.cost_usd,
        }),
        _ => None,
    }
}

/// Every entry the store keeps of the run `id`'s transcript, in order: a
/// message, or a rewrite with the plugin that stored it and its stats.
async fn transcript(
    store: &heiko_store::Store,
    id: &str,
) -> Vec<TranscriptEntry> {
    let view = store.transcript(id).await.unwrap_or_default();
    let latest = view.latest().map(|edit| TranscriptEntry::Context {
        plugin: edit.plugin.clone(),
        body: edit.details.clone(),
        trigger: edit.trigger,
    });
    latest
        .into_iter()
        .chain(view.iter().map(|message| TranscriptEntry::Message {
            role: message.role(),
            message: message.clone(),
        }))
        .collect()
}

/// A request's settings, as JSON: what a test compares.
fn settings(
    settings: &heiko_ai::responses::request::Settings,
) -> RequestSettings {
    RequestSettings {
        model: settings.model.clone(),
        instructions: settings.instructions.clone(),
        reasoning: settings.reasoning,
        text_format: settings.text_format.clone(),
        max_output_tokens: settings.max_output_tokens,
        tools: settings
            .tools
            .iter()
            .map(|tool| tool.name.clone())
            .collect(),
    }
}

/// What the store keeps of the run `id`: the context's rewrites, by
/// plugin, and the plugin's last state and its log lines.
async fn stored(
    plugin: &str,
    store: &heiko_store::Store,
    id: &str,
) -> StoredRun {
    let rewrites: Vec<RewriteEntry> = store
        .transcript(id)
        .await
        .unwrap_or_default()
        .latest()
        .into_iter()
        .map(|edit| {
            serde_json::from_value(edit.details.clone()).unwrap_or_default()
        })
        .collect();
    let records: Vec<crate::Record> = store
        .records(id, crate::NAME)
        .await
        .unwrap_or_default()
        .iter()
        .filter_map(|body| serde_json::from_str(body).ok())
        .collect();
    let state = records.iter().rev().find_map(|record| match record {
        crate::Record::State { plugin: of, state } if of == plugin => {
            Some(state.clone())
        }
        _ => None,
    });
    let logs: Vec<String> = records
        .iter()
        .filter_map(|record| match record {
            crate::Record::Log { plugin: of, lines } if of == plugin => {
                Some(lines.clone())
            }
            _ => None,
        })
        .flatten()
        .collect();
    StoredRun {
        rewrites,
        state,
        logs,
    }
}

/// What the model was sent, each request in order: its settings, and
/// its messages.
fn requests(llm: &ScriptedModel) -> Vec<RequestRecord> {
    llm.requests()
        .into_iter()
        .map(|request| {
            let sent = settings(&request.settings);
            RequestRecord {
                flat: sent.clone(),
                settings: sent,
                messages: request.transcript,
            }
        })
        .collect()
}

/// Each blob `state` refers to, `{ id, digest, size_bytes }`, read back
/// whole from `dir`: its id to its bytes in base64.
async fn read_back(dir: &Path, state: &Value) -> BTreeMap<String, String> {
    let mut refs = Vec::new();
    blob_refs(state, &mut refs);
    let mut out = BTreeMap::new();
    for (id, blob) in refs {
        if let Ok(data) = crate::files::blob(dir.to_owned(), &blob).await {
            out.insert(id, data);
        }
    }
    out
}

fn blob_refs(value: &Value, found: &mut Vec<(String, Value)>) {
    match value {
        Value::Object(map) => {
            if let Ok(blob) = serde_json::from_value::<BlobRef>(value.clone()) {
                found.push((blob.id, value.clone()));
            } else {
                map.values().for_each(|value| blob_refs(value, found));
            }
        }
        Value::Array(items) => {
            items.iter().for_each(|value| blob_refs(value, found));
        }
        _ => {}
    }
}

/// What a run's events say: each call's result, what the plugins were
/// charged, and the plugin's state at the end.
fn came_to(
    plugin: &str,
    events: &[RunEvent],
) -> (Vec<ToolCallResult>, f64, Value) {
    let results: Vec<ToolCallResult> = events
        .iter()
        .filter_map(|event| match event {
            RunEvent::ToolEnd {
                output, is_error, ..
            } => Some(ToolCallResult {
                text: output.text_content(),
                error: *is_error,
            }),
            _ => None,
        })
        .collect();
    let state = events
        .iter()
        .rev()
        .find_map(|event| match event {
            RunEvent::PluginReport { body, .. } => {
                let parsed: PluginReportBody =
                    serde_json::from_value(body.clone()).ok()?;
                (parsed.plugin == plugin).then_some(parsed.state).flatten()
            }
            _ => None,
        })
        .unwrap_or(Value::Null);
    let charged: f64 = events
        .iter()
        .filter_map(|event| match event {
            RunEvent::PluginCharged { usage, .. } => Some(usage.cost.total),
            _ => None,
        })
        .sum();
    (results, charged, state)
}

/// Each file under `dir`, its path there to its text.
fn tree(dir: &Path) -> BTreeMap<String, String> {
    fn walk(dir: &Path, at: &Path, found: &mut BTreeMap<String, String>) {
        let Ok(entries) = std::fs::read_dir(at) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(dir, &path, found);
            } else if let (Ok(text), Ok(name)) =
                (std::fs::read_to_string(&path), path.strip_prefix(dir))
            {
                found.insert(name.display().to_string(), text);
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(dir, dir, &mut found);
    found
}

/// What tells the loop's plugins the commit each turn leaves, from the
/// spec's `commits`.
struct Commits {
    plugins: LuauPlugins,
    commits: Vec<Commit>,
}

#[async_trait]
impl heiko_agent::plugin::Plugin for Commits {
    fn name(&self) -> &str {
        "t.loop commits"
    }

    async fn start(
        &self,
        _plan: &mut heiko_agent::plugin::RunPlan,
        _ctx: &heiko_agent::plugin::PluginCtx,
    ) -> Result<
        Box<dyn heiko_agent::plugin::PluginRun>,
        heiko_agent::plugin::PluginError,
    > {
        Ok(Box::new(Commits {
            plugins: self.plugins.clone(),
            commits: self.commits.clone(),
        }))
    }
}

#[async_trait]
impl heiko_agent::plugin::PluginRun for Commits {
    async fn on_event(
        &mut self,
        event: &RunEvent,
        _ctx: &heiko_agent::plugin::PluginCtx,
    ) {
        let RunEvent::TurnEnd { turn, .. } = event else {
            return;
        };
        if let Some(commit) =
            self.commits.iter().find(|commit| commit.turn == *turn)
        {
            self.plugins.heard(&heiko_ui_plugin::TurnCommit {
                change_id: commit.change.clone(),
                paths: commit.paths.clone(),
            });
        }
    }
}

fn workspace(
    dir: &Path,
    files: &Value,
) -> Result<BTreeMap<String, String>, String> {
    let mut written = BTreeMap::new();
    std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    for (path, content) in files.as_object().into_iter().flatten() {
        let parsed: WorkspaceFile = serde_json::from_value(content.clone())
            .map_err(|_| {
                format!(
                    "files[{path}] is a text, {{ base64 }} or {{ png }}, not {content}"
                )
            })?;
        let bytes = match parsed {
            WorkspaceFile::Text(text) => text.into_bytes(),
            WorkspaceFile::Base64 { base64 } => {
                base64::engine::general_purpose::STANDARD
                    .decode(base64)
                    .map_err(|error| format!("files[{path}]: {error}"))?
            }
            WorkspaceFile::Png { png: spec } => png(spec.width, spec.height)?,
        };
        let at = dir.join(path);
        if !at.starts_with(dir) || path.contains("..") {
            return Err(format!("files[{path}] is not in the workspace"));
        }
        if let Some(parent) = at.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| error.to_string())?;
        }
        written.insert(
            path.clone(),
            base64::engine::general_purpose::STANDARD.encode(&bytes),
        );
        std::fs::write(&at, bytes).map_err(|error| error.to_string())?;
    }
    Ok(written)
}

fn png(width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    image::RgbImage::new(width.max(1), height.max(1))
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    Ok(bytes)
}

/// The scripted model `turns` gives.
fn model(turns: &[Value]) -> Result<ScriptedModel, String> {
    let mut llm = ScriptedModel::new();
    for (at, turn) in turns.iter().enumerate() {
        let raw_parts: Vec<Value> = match turn {
            Value::Array(parts) => parts.clone(),
            part => vec![part.clone()],
        };
        let mut parts = Vec::with_capacity(raw_parts.len());
        for part in &raw_parts {
            if !part.is_object() {
                return Err(format!("model[{}]: a part is a table", at + 1));
            }
            if part.get("tool").is_some()
                && !(part["args"].is_object() || part["args"].is_null())
            {
                return Err(format!(
                    "model[{}]: a tool's `args` is a table",
                    at + 1
                ));
            }
            let parsed: ModelPart = serde_json::from_value(part.clone())
                .map_err(|error| format!("model[{}]: {error}", at + 1))?;
            parts.push(parsed);
        }
        llm = llm.turn(move |mut turn: TurnBuilder| {
            for part in parts {
                if let Some(text) = part.thinking {
                    turn = turn.thinking(&text);
                }
                if let Some(text) = part.text {
                    turn = turn.text(&text);
                }
                if let Some(tool) = part.tool {
                    let args = Value::Object(part.args.unwrap_or_default());
                    turn = turn.tool_call(&tool, args);
                }
                if let Some(usage) = part.usage {
                    turn = turn.usage(usage.input, usage.output);
                }
                if let Some(usd) = part.cost {
                    turn = turn.cost(usd);
                }
                if let Some(ms) = part.delay {
                    turn = turn.delay(Duration::from_millis(ms));
                }
                if let Some(failure) = part.failure {
                    let class = match failure.class.as_deref() {
                        Some("retryable") => heiko_ai::retry::Class::Retryable,
                        Some("context_overflow") => {
                            heiko_ai::retry::Class::ContextOverflow
                        }
                        _ => heiko_ai::retry::Class::Fatal,
                    };
                    turn = turn.failure(
                        failure.message.as_deref().unwrap_or(""),
                        class,
                    );
                }
                if let Some(error) = part.error {
                    turn = turn.error(
                        error.code.as_deref().unwrap_or("error"),
                        error.message.as_deref().unwrap_or(""),
                    );
                }
                match part.stop.as_deref() {
                    Some("length") => turn = turn.stop(StopReason::Length),
                    Some("error") => turn = turn.stop(StopReason::Error),
                    Some("aborted") => turn = turn.stop(StopReason::Aborted),
                    _ => {}
                }
            }
            turn
        });
    }
    Ok(llm)
}

/// A single set of rules and a record of requests across sessions.
struct Rules {
    fake: FakeDecider,
}

impl Rules {
    fn new(spec: &Value) -> Result<Self, String> {
        let parsed: DecideSpec = serde_json::from_value(spec.clone())
            .map_err(|error| error.to_string())?;
        let (status, rules) = match parsed {
            DecideSpec::Rules(rules) => (None, rules),
            DecideSpec::Config { error, rules } => (
                error
                    .map(u16::try_from)
                    .transpose()
                    .map_err(|error| error.to_string())?,
                rules,
            ),
        };
        let fake = FakeDecider::new(move |request| {
            if let Some(status) = status {
                return Err(DecideError::Status(status));
            }
            let mut answers = BTreeMap::new();
            for id in request.questions.keys() {
                let held = held(&request.state, id);
                let rule = rules.iter().find(|rule| {
                    rule.id
                        .as_deref()
                        .is_none_or(|prefix| id.starts_with(prefix))
                        && rule
                            .has
                            .as_deref()
                            .is_none_or(|text| held.contains(text))
                });
                let Some(rule) = rule else {
                    return Err(DecideError::MissingAnswer(id.clone()));
                };
                answers.insert(id.clone(), answer(rule));
            }
            Ok(heiko_decide::fake::response(answers, request))
        });
        Ok(Self { fake })
    }

    /// Each request asked: its question ids and its state.
    fn asked(&self) -> Vec<DecideAsked> {
        self.fake
            .requests()
            .iter()
            .map(|request| DecideAsked {
                questions: request.questions.keys().cloned().collect(),
                state: request.state.clone(),
            })
            .collect()
    }
}

/// What `state` holds of the question `id`: the object whose `id` it is,
/// as JSON; empty when there is none.
fn held(state: &Value, id: &str) -> String {
    match state {
        Value::Object(map)
            if map.get("id").and_then(Value::as_str) == Some(id) =>
        {
            state.to_string()
        }
        Value::Object(map) => map
            .values()
            .map(|value| held(value, id))
            .find(|found| !found.is_empty())
            .unwrap_or_default(),
        Value::Array(items) => items
            .iter()
            .map(|value| held(value, id))
            .find(|found| !found.is_empty())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

fn answer(rule: &DecideRule) -> Answer {
    if let Some(choice) = &rule.choice {
        return Answer::Choice {
            choice: choice.clone(),
            probabilities: rule.probabilities.clone(),
            confidence: rule.confidence.unwrap_or(1.0),
        };
    }
    if let Some(score) = rule.score {
        return Answer::Score {
            score,
            probabilities: rule.probabilities.clone(),
            confidence: rule.confidence.unwrap_or(1.0),
        };
    }
    Answer::Predicate {
        predicate: rule.predicate.unwrap_or(0.5),
    }
}

/// A fake tool: its answers in order, the last kept.
struct Fake {
    name: String,
    answers: Vec<FakeAnswer>,
    next: std::sync::atomic::AtomicUsize,
}

impl Fake {
    fn new(name: &str, answers: &Value) -> Self {
        let parse = |value: &Value| {
            serde_json::from_value::<FakeAnswer>(value.clone())
                .unwrap_or_else(|_| FakeAnswer::Other(value.clone()))
        };
        let answers = match answers {
            Value::Array(answers) => answers.iter().map(parse).collect(),
            answer => vec![parse(answer)],
        };
        Self {
            name: name.to_owned(),
            answers,
            next: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

static PARAMETERS: std::sync::LazyLock<Value> =
    std::sync::LazyLock::new(|| json!({ "type": "object" }));

#[async_trait]
impl AgentTool for Fake {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        "A fake tool of the test's."
    }

    fn parameters(&self) -> &Value {
        &PARAMETERS
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let index =
            self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let at = index.min(self.answers.len().saturating_sub(1));
        match self.answers.get(at) {
            Some(FakeAnswer::Text(text)) => {
                Ok(ToolOutput::text(filled(text, &args)))
            }
            Some(FakeAnswer::Error { error }) => {
                Err(filled(error, &args).into())
            }
            Some(FakeAnswer::Other(other)) => {
                Ok(ToolOutput::text(other.to_string()))
            }
            None => Ok(ToolOutput::text(Value::Null.to_string())),
        }
    }
}

/// `text` with the call's arguments in it: `{name}` is the argument
/// `name`, `{text*name}` is `text` that many times. Anything else in braces
/// stays as it is.
fn filled(text: &str, args: &Value) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let inside = &after[..close];
        let made = match inside.rsplit_once('*') {
            Some((repeated, name)) => args[name]
                .as_u64()
                .map(|times| repeated.repeat(times as usize)),
            None => match &args[inside] {
                Value::String(value) => Some(value.clone()),
                Value::Null => None,
                value => Some(value.to_string()),
            },
        };
        match made {
            Some(made) => out.push_str(&made),
            None => {
                out.push('{');
                out.push_str(inside);
                out.push('}');
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// A model that counts how many of its responses are going on at once,
/// the most it saw: what a plugin's limit on its own requests shows.
#[derive(Clone)]
struct Counted {
    inner: ScriptedModel,
    now: Arc<std::sync::atomic::AtomicUsize>,
    most: Arc<std::sync::atomic::AtomicUsize>,
}

impl Counted {
    fn new(inner: ScriptedModel) -> Self {
        Self {
            inner,
            now: Arc::default(),
            most: Arc::default(),
        }
    }

    fn most(&self) -> usize {
        self.most.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl heiko_ai::llm::Llm for Counted {
    fn supports_output_token_limit(&self) -> bool {
        self.inner.supports_output_token_limit()
    }

    fn open(
        &self,
        settings: heiko_ai::responses::request::Settings,
    ) -> futures_util::future::BoxFuture<
        'static,
        Result<Box<dyn heiko_ai::llm::LlmSession>, heiko_ai::llm::LlmError>,
    > {
        use futures_util::FutureExt as _;
        let opening = self.inner.open(settings);
        let (now, most) = (self.now.clone(), self.most.clone());
        async move {
            let session = opening.await?;
            Ok(Box::new(CountedSession { session, now, most })
                as Box<dyn heiko_ai::llm::LlmSession>)
        }
        .boxed()
    }
}

struct CountedSession {
    session: Box<dyn heiko_ai::llm::LlmSession>,
    now: Arc<std::sync::atomic::AtomicUsize>,
    most: Arc<std::sync::atomic::AtomicUsize>,
}

/// One response going on, until its stream is dropped.
struct Going(Arc<std::sync::atomic::AtomicUsize>);

impl Drop for Going {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl heiko_ai::llm::LlmSession for CountedSession {
    fn settings(&self) -> &heiko_ai::responses::request::Settings {
        self.session.settings()
    }

    fn set_reasoning(
        &mut self,
        effort: Option<heiko_ai::responses::request::ReasoningEffort>,
    ) {
        self.session.set_reasoning(effort);
    }

    fn respond(
        &mut self,
        transcript: &[heiko_ai::message::Message],
        timestamp: heiko_ai::message::Timestamp,
    ) -> heiko_ai::llm::EventStream {
        use std::sync::atomic::Ordering;
        let going = self.now.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(going, Ordering::SeqCst);
        let guard = Going(self.now.clone());
        self.session
            .respond(transcript, timestamp)
            .map(move |event| {
                let _ = &guard;
                event
            })
            .boxed()
    }

    fn warm_up(
        &mut self,
        timestamp: heiko_ai::message::Timestamp,
    ) -> futures_util::future::BoxFuture<
        'static,
        Result<heiko_ai::message::Usage, heiko_ai::llm::LlmError>,
    > {
        self.session.warm_up(timestamp)
    }
}
