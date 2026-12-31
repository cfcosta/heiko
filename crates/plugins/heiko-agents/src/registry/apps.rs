//! An owner has a collection of apps. Code lives in the same immutable
//! package archive as agent definitions. The live selection, data and
//! rendered view change in one transaction, after all Luau has returned.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use anyhow::{Context, ensure};
use heiko_ui_plugin::{
    agents::{
        AgentId,
        Directory,
        MessageText,
        apps::{
            App,
            AppEffect,
            AppId,
            AppRevision,
            AppValue,
            Change,
            ChangedFile,
            Drawn,
            Edition,
            Export,
            FileChange,
            Label,
            MAX_CHANGES,
            MAX_EFFECTS,
            Place,
            Preview,
            Seen,
            Sheet,
            Step,
            Submit,
            Target,
            View,
            ViewVersion,
        },
        authored::{Application, Files},
    },
    luau::CompiledPackage,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    DESCRIBE_LIMIT,
    Registry,
    Revision,
    package::{Package, Passed},
    workspace::{Activation, Input},
};

// Keep a single agent's catalog bounded even if authored code returns
// a giant view. The model and source never travel in the UI catalog.
pub(super) const MAX_APPS: usize = 12;
const MAX_VIEW: usize = 32 * 1024;
const MAX_DATA: usize = 256 * 1024;

pub(super) type Collection = BTreeMap<AppId, Installed>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Installed {
    code: Revision,
    previous: Option<Revision>,
    version: ViewVersion,
    pub(super) installation: Edition,
    data: Data,
    view: View,
    /// The last presses, oldest first. They outlive a new program, as the
    /// records do.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    changes: Vec<Change>,
    #[serde(default)]
    seen: Seen,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Value")]
struct Data(AppValue);

impl Data {
    fn snapshot(&self, clock: &dyn crate::clock::Clock) -> Value {
        json!({"data":self,"today":crate::clock::day(clock,clock.now())})
    }
}

impl TryFrom<Value> for Data {
    type Error = &'static str;
    fn try_from(value: Value) -> Result<Self, Self::Error> {
        if !(value.is_object() || value.is_array()) {
            return Err("An app must return a table of data");
        }
        if value.to_string().len() > MAX_DATA {
            return Err("The app data exceeds 256 KiB");
        }
        Ok(Self(value.try_into()?))
    }
}

impl Installed {
    fn public(&self, app: &AppId) -> App {
        App {
            target: Target {
                app: app.clone(),
                version: self.version,
            },
            view: self.view.clone(),
            installation: self.installation,
            can_revert: self.previous.is_some(),
            changes: self.changes.clone(),
            proposed: Vec::new(),
        }
    }

    fn intent_with_view(
        &self,
        view: &View,
        submit: &Submit,
    ) -> anyhow::Result<Value> {
        let page = view.page(submit.page).context("Unknown app page")?;
        let (action, args) = page
            .buttons()
            .nth(usize::from(submit.button.get() - 1))
            .context("Unknown app button")?;
        let mut fields: BTreeMap<_, _> = page
            .inputs()
            .map(|field| (field.id.as_str(), &field.initial))
            .chain(
                page.choices()
                    .map(|choice| (choice.id.as_str(), &choice.initial)),
            )
            .collect();
        for (id, value) in &submit.fields {
            *fields
                .get_mut(id.as_str())
                .context("Unexpected app field")? = value;
        }
        Ok(
            json!({"data":self.data,"action":action,"args":args,"fields":fields}),
        )
    }

    fn intent(&self, submit: &Submit) -> anyhow::Result<Value> {
        self.intent_with_view(&self.view, submit)
    }
}

/// One interaction samples the host clock once, even if rendering the
/// new state takes it across midnight. Each call runs in a fresh VM.
struct Runtime<'a> {
    code: &'a dyn CompiledPackage,
    ctx: Map<String, Value>,
}

impl<'a> Runtime<'a> {
    fn new(
        clock: &dyn crate::clock::Clock,
        code: &'a dyn CompiledPackage,
    ) -> Self {
        Self::with_ctx(clock, code, Map::new())
    }

    fn with_ctx(
        clock: &dyn crate::clock::Clock,
        code: &'a dyn CompiledPackage,
        mut extra: Map<String, Value>,
    ) -> Self {
        extra.insert(
            "today".to_owned(),
            Value::String(crate::clock::day(clock, clock.now())),
        );
        Self { code, ctx: extra }
    }

    async fn run(
        &self,
        script: &'static str,
        input: Value,
    ) -> anyhow::Result<Value> {
        self.code
            .evaluate(
                self.code.entry(),
                script,
                json!({"payload":input,"ctx":self.ctx}),
                DESCRIBE_LIMIT,
                CancellationToken::new(),
            )
            .await
            .map_err(anyhow::Error::msg)
    }

    async fn data(
        &self,
        script: &'static str,
        input: Value,
    ) -> anyhow::Result<Data> {
        Data::try_from(self.run(script, input).await?)
            .map_err(anyhow::Error::msg)
    }

    async fn update(
        &self,
        input: Value,
    ) -> anyhow::Result<(Data, Vec<AppEffect>)> {
        let raw = self
            .run(
                r#"
                local p = input.payload
                local result = table.pack(require("app").update(p.data, p.action, p.args, p.fields, input.ctx))
                assert(result.n >= 1 and result.n <= 2, "Return data, or data and effects")
                return { data = result[1], effects = result[2] }
            "#,
                input,
            )
            .await?;
        let data =
            Data::try_from(raw["data"].clone()).map_err(anyhow::Error::msg)?;
        let effects: Vec<AppEffect> = match raw.get("effects") {
            None | Some(Value::Null) => Vec::new(),
            Some(value) => serde_json::from_value(value.clone())
                .context("Invalid app effects")?,
        };
        ensure!(
            effects.len() <= MAX_EFFECTS,
            "An app update may return at most {MAX_EFFECTS} effects"
        );
        Ok((data, effects))
    }

    async fn render(&self, data: &Data) -> anyhow::Result<View> {
        let value = self.run(r#"
            local app = require("app")
            assert(type(app.init) == "function", "Export init(ctx)")
            assert(type(app.update) == "function", "Export update(data, action, args, fields, ctx)")
            local result = table.pack(app.view(input.payload, input.ctx))
            assert(result.n == 1, "Return exactly one view")
            return {view = result[1], export = type(app.export) == "function"}
        "#,data.0.as_json().clone()).await?;
        ensure!(
            value["view"].to_string().len() <= MAX_VIEW,
            "The rendered app exceeds 32 KiB"
        );
        #[derive(Deserialize)]
        struct Render {
            view: View,
            export: bool,
        }
        let Render { view, export } =
            serde_json::from_value(value).context("Invalid app view")?;
        ensure!(
            export
                || view.pages().iter().all(|p| p.downloads().next().is_none()),
            "A CSV action requires export(data, action, args, ctx)"
        );
        Ok(view)
    }
}

/// This is the entire capability issued with an app handoff. There is
/// no record data, rendered view, owner credential or write handle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SharedApp {
    pub(crate) target: Target,
    installation: Edition,
    code: Revision,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Proposal {
    code: Revision,
    pub(crate) summary: MessageText,
    #[serde(default)]
    pub(crate) step: Option<Step>,
}

impl Proposal {
    pub(crate) fn revision(&self) -> String {
        self.code.key()
    }

    /// A retry comes from another step.
    pub(crate) fn same_change(&self, other: &Self) -> bool {
        self.code == other.code && self.summary == other.summary
    }
}

/// How a proposal stands against what is installed now.
pub(crate) struct Standing {
    pub(crate) published: bool,
    pub(crate) outdated: bool,
}

/// What a change does to each file, against the published ones.
fn changed_files(
    old: &Files<Application>,
    new: &Files<Application>,
) -> Vec<ChangedFile> {
    use similar::{ChangeTag, TextDiff};

    let (old, new) = (old.to_modules(), new.to_modules());
    let paths: BTreeSet<_> = old.keys().chain(new.keys()).collect();
    paths
        .into_iter()
        .filter_map(|path| {
            let (before, after) = (old.get(path), new.get(path));
            if before == after {
                return None;
            }
            let kind = match (before, after) {
                (None, _) => FileChange::Added,
                (_, None) => FileChange::Removed,
                _ => FileChange::Modified,
            };
            let [before, after] =
                [before, after].map(|text| text.map_or("", String::as_str));
            let diff = TextDiff::from_lines(before, after);
            let count = |tag| {
                diff.iter_all_changes().filter(|c| c.tag() == tag).count()
            };
            Some(ChangedFile {
                path: path.clone(),
                kind,
                added: count(ChangeTag::Insert),
                removed: count(ChangeTag::Delete),
                diff: diff
                    .unified_diff()
                    .context_radius(3)
                    .header(path, path)
                    .to_string(),
            })
        })
        .collect()
}

/// A trial always runs on a copy and cannot switch the live target.
struct Trial {
    package: Package<Passed<()>>,
    data: Data,
    view: View,
}

impl Trial {
    async fn run(
        sandbox: super::Sandbox<'_>,
        data: Option<Data>,
        source: Package<Files<Application>>,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<Self> {
        let package = source.compile(sandbox.luau).await?.test(()).await?;
        let runtime = Runtime::with_ctx(
            sandbox.clock,
            package.stage.code.as_ref(),
            extra_ctx,
        );
        let data = match data {
            Some(data) => data,
            None => {
                runtime
                    .data(
                        r#"return require("app").init(input.ctx)"#,
                        Value::Null,
                    )
                    .await?
            }
        };
        let view = runtime.render(&data).await?;
        Ok(Self {
            package,
            data,
            view,
        })
    }

    fn preview(&self) -> Value {
        json!({"view": self.view, "tests": self.package.stage.tests})
    }
}

impl super::Sandbox<'_> {
    pub(super) async fn test_app(
        self,
        entry: std::path::PathBuf,
        files: Files<Application>,
    ) -> anyhow::Result<(super::WorkspaceTest, Value)> {
        let trial = Trial::run(self, None, Package::new(files)?, Map::new())
            .await
            .with_context(|| entry.display().to_string())?;
        let report = super::WorkspaceTest::App {
            entry,
            pages: trial.view.pages().len(),
            tests: trial.package.stage.tests.len(),
        };
        Ok((report, trial.data.snapshot(self.clock)))
    }
}

const BUSY: &str =
    "The app's records keep changing. Publish again when editing slows down.";
const CHANGED_SINCE: &str = "The app changed after this was proposed. Ask its \
                             agent to bring the change up to date.";

/// Only an owner's candidate has a publication path. A teammate's
/// proposal or an offline test can produce a Trial, never a Candidate.
struct Candidate {
    base: Option<(ViewVersion, Revision)>,
    changes: Vec<Change>,
    trial: Trial,
    source: Activation<Application>,
}

enum Attempt {
    Installed(App),
    RecordsChanged,
}

impl Candidate {
    async fn prepare(
        registry: &Registry,
        owner: AgentId,
        id: AppId,
        old: Option<Installed>,
        input: Input,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<Self> {
        let source = Activation::<Application> {
            owner,
            key: id,
            base: old.as_ref().map(|app| app.installation),
            input,
        };
        let package = source.package(registry).await?;
        let changes = old
            .as_ref()
            .map(|app| app.changes.clone())
            .unwrap_or_default();
        let (base, data) =
            old.map(|app| ((app.version, app.code), app.data)).unzip();
        let trial =
            Trial::run(registry.sandbox()?, data, package, extra_ctx).await?;
        Ok(Self {
            base,
            changes,
            trial,
            source,
        })
    }

    async fn install(self, registry: &Registry) -> anyhow::Result<Attempt> {
        let Self {
            base,
            changes,
            trial,
            source,
        } = self;
        let owner = source.owner;
        let (version, previous) = base.unzip();
        let code = trial.package.revision();
        ensure!(previous != Some(code), "This program is already installed");
        trial.package.save(registry).await?;
        let registry = registry.clone();
        let slot = registry.0.apps.slot(owner);
        slot.publish(async move {
            let host = &registry;
            // The owner lock serializes all view and source commits. A
            // concurrent edit must be rendered again, never overwritten.
            let current = registry
                .0
                .apps
                .read(owner, |apps| {
                    apps.get(&source.key)
                        .map(|app| (app.installation, app.version))
                })
                .await?;
            let (installation, current_view) = current.unzip();
            ensure!(
                source.base == installation,
                "The installed app changed. Read the workspace again."
            );
            if version != current_view {
                return Ok(Attempt::RecordsChanged);
            }
            let next = Installed {
                code,
                previous,
                version: ViewVersion::fresh(),
                installation: Edition::fresh(),
                data: trial.data,
                // Another program may draw the same record otherwise.
                seen: Seen::of(&trial.view),
                view: trial.view,
                changes,
            };
            let (app, _) = registry
                .0
                .apps
                .stage(owner, move |apps| {
                    ensure!(
                        previous.is_some() || apps.len() < MAX_APPS,
                        "This agent already has 12 apps"
                    );
                    let public = next.public(&source.key);
                    apps.insert(source.key.clone(), next);
                    Ok((public, source.commit(host, previous)))
                })
                .await?;
            (registry.0.refresh)();
            Ok(Attempt::Installed(app))
        })
        .await
    }
}

/// Intermediate state between running an app's pure `update(...)` and
/// committing its new data + post-effect rendered view.
pub(crate) struct PlannedSubmit {
    pub(crate) target: Target,
    code: Revision,
    data: Data,
    pub(crate) effects: Vec<AppEffect>,
    press: Press,
}

/// A press on its way: the page it was on, who pressed, and what they saw.
struct Press {
    page: Label,
    step: Option<Step>,
    seen: View,
}

impl Registry {
    pub(crate) async fn preview_app_with_ctx(
        &self,
        owner: AgentId,
        request: AppRevision,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<Value> {
        Ok(self
            .candidate(owner, request, extra_ctx)
            .await?
            .trial
            .preview())
    }

    pub(crate) async fn share_app(
        &self,
        owner: AgentId,
        target: Target,
    ) -> anyhow::Result<SharedApp> {
        let app = self.selected(owner, &target).await?;
        Ok(SharedApp {
            target,
            installation: app.installation,
            code: app.code,
        })
    }

    async fn modules(
        &self,
        code: Revision,
    ) -> anyhow::Result<Files<Application>> {
        Ok(Package::open(self, code).await?.stage)
    }

    pub(crate) async fn checkout(
        &self,
        share: &SharedApp,
    ) -> anyhow::Result<Value> {
        let files = self.modules(share.code).await?;
        Ok(json!({"app":share.target.app, "files":files}))
    }

    /// A teammate may test a program only with fresh data. The owner
    /// must choose to preview it against real records, then publish it.
    pub(crate) async fn propose(
        &self,
        share: &SharedApp,
        files: Files<Application>,
        summary: MessageText,
        step: Option<Step>,
    ) -> anyhow::Result<Proposal> {
        let source = Package::new(files)?;
        ensure!(
            source.revision() != share.code,
            "The proposed code is unchanged"
        );
        let trial =
            Trial::run(self.sandbox()?, None, source, Map::new()).await?;
        trial.package.save(self).await?;
        Ok(Proposal {
            code: trial.package.revision(),
            summary,
            step,
        })
    }

    /// None once the app is gone.
    pub(crate) async fn standing(
        &self,
        owner: AgentId,
        share: &SharedApp,
        proposal: &Proposal,
    ) -> anyhow::Result<Option<Standing>> {
        let current = self.current(owner, &share.target.app).await?;
        Ok(current.map(|current| Standing {
            published: current.code == proposal.code,
            outdated: current.installation != share.installation,
        }))
    }

    /// The change on a copy of the current records, as the person sees it
    /// before it is live.
    pub(crate) async fn preview_change(
        &self,
        owner: AgentId,
        share: &SharedApp,
        proposal: &Proposal,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<Preview> {
        let current = self
            .current(owner, &share.target.app)
            .await?
            .context("The shared app is gone")?;
        let old = self.modules(current.code).await?;
        let package = Package::open(self, proposal.code).await?;
        let files = changed_files(&old, &package.stage);
        let trial =
            Trial::run(self.sandbox()?, Some(current.data), package, extra_ctx)
                .await;
        let (drawn, tests) = match trial {
            Ok(trial) => (Drawn::View(trial.view), trial.package.stage.tests),
            Err(error) => (Drawn::Failed(format!("{error:#}")), Vec::new()),
        };
        Ok(Preview {
            revision: proposal.revision(),
            drawn,
            tests,
            files,
        })
    }

    /// Installs exactly the proposed code, by the same path as the owner's
    /// own publication. A program installed since the handoff is never
    /// overwritten.
    pub(crate) async fn publish_change(
        &self,
        owner: AgentId,
        share: &SharedApp,
        proposal: &Proposal,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<App> {
        for _ in 0..3 {
            let app = share.target.app.clone();
            let old = self
                .current(owner, &app)
                .await?
                .context("The shared app is gone")?;
            ensure!(old.installation == share.installation, CHANGED_SINCE);
            let candidate = Candidate::prepare(
                self,
                owner,
                app,
                Some(old),
                Input::Archive(proposal.code),
                extra_ctx.clone(),
            )
            .await?;
            if let Attempt::Installed(app) = candidate.install(self).await? {
                return Ok(app);
            }
        }
        anyhow::bail!(BUSY)
    }

    pub(crate) async fn review(
        &self,
        owner: AgentId,
        share: &SharedApp,
        proposal: &Proposal,
    ) -> anyhow::Result<Value> {
        let app = &share.target.app;
        let current = self
            .current(owner, app)
            .await?
            .context("The shared app is gone")?;
        let files = self.modules(proposal.code).await?;
        // Keep intervening record edits. A code change requires a new
        // comparison even when the original program was later restored.
        let outdated = current.installation != share.installation;
        Ok(json!({
            "summary":proposal.summary,
            "outdated":outdated,
            "published":current.code == proposal.code,
            "app":app,"files":files,
        }))
    }

    pub async fn apps(&self, owner: AgentId) -> anyhow::Result<Vec<App>> {
        self.0
            .apps
            .read(owner, |apps| {
                apps.iter().map(|(id, a)| a.public(id)).collect()
            })
            .await
    }

    async fn current(
        &self,
        owner: AgentId,
        id: &AppId,
    ) -> anyhow::Result<Option<Installed>> {
        ensure!(self.0.roster.lookup(owner).is_some(), "Unknown agent");
        self.0.apps.read(owner, |apps| apps.get(id).cloned()).await
    }

    async fn selected(
        &self,
        owner: AgentId,
        target: &Target,
    ) -> anyhow::Result<Installed> {
        let app = self
            .current(owner, &target.app)
            .await?
            .context("Unknown app")?;
        ensure!(
            target.version == app.version,
            "App changed. Open its latest version."
        );
        Ok(app)
    }

    /// A snapshot is scoped to the caller's owner. Neither test nor live
    /// polls can act on the app or obtain any of its source files.
    pub(crate) async fn poll_app(
        &self,
        owner: AgentId,
        id: &AppId,
    ) -> Result<Value, String> {
        self.observe_app(owner, id).await.map(|(sample, _)| sample)
    }

    pub(super) async fn observe_app(
        &self,
        owner: AgentId,
        id: &AppId,
    ) -> Result<(Value, Target), String> {
        let apps = self
            .0
            .apps
            .snapshot(owner)
            .await
            .map_err(|_| "Cannot read the app's records".to_owned())?;
        let app = apps.get(id).ok_or_else(|| {
            format!(
                "Publish the {} app in your own workspace before watching it.",
                id.as_str()
            )
        })?;
        let target = Target {
            app: id.clone(),
            version: app.version,
        };
        Ok((app.data.snapshot(self.0.clock.as_ref()), target))
    }

    /// Called under the apps publication lock, held through the inbox write.
    pub(super) async fn check_observations(
        &self,
        owner: AgentId,
        observed: &[Target],
    ) -> anyhow::Result<()> {
        let apps = self.0.apps.snapshot(owner).await?;
        for target in observed {
            ensure!(
                apps.get(&target.app).map(|app| app.version)
                    == Some(target.version),
                "App '{}' changed during testing. Publish the program again.",
                target.app.as_str()
            );
        }
        Ok(())
    }

    pub async fn read_app(
        &self,
        owner: AgentId,
        id: &AppId,
    ) -> anyhow::Result<Value> {
        let app = self.current(owner, id).await?.context("Unknown app")?;
        let files = self.modules(app.code).await?;
        Ok(
            json!({"app":App { changes: Vec::new(), ..app.public(id) },"files":files,"data":app.data}),
        )
    }

    async fn candidate(
        &self,
        owner: AgentId,
        request: AppRevision,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<Candidate> {
        let AppRevision { app, stamp } = request;
        let old = self.current(owner, &app).await?;
        Candidate::prepare(
            self,
            owner,
            app,
            old,
            Input::Draft(stamp),
            extra_ctx,
        )
        .await
    }

    pub async fn publish_app(
        &self,
        owner: AgentId,
        request: AppRevision,
    ) -> anyhow::Result<App> {
        self.publish_app_with_ctx(owner, request, Map::new()).await
    }

    pub(crate) async fn publish_app_with_ctx(
        &self,
        owner: AgentId,
        request: AppRevision,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<App> {
        // Reopen the same stamp on every attempt. Record edits can be
        // retried but a new activation or draft will fail the next read.
        for _ in 0..3 {
            let candidate = self
                .candidate(owner, request.clone(), extra_ctx.clone())
                .await?;
            if let Attempt::Installed(app) = candidate.install(self).await? {
                return Ok(app);
            }
        }
        anyhow::bail!(BUSY)
    }

    pub async fn revert_app(
        &self,
        owner: AgentId,
        target: Target,
    ) -> anyhow::Result<App> {
        self.revert_app_with_ctx(owner, target, Map::new()).await
    }

    pub(crate) async fn revert_app_with_ctx(
        &self,
        owner: AgentId,
        target: Target,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<App> {
        let old = self.selected(owner, &target).await?;
        let previous = old.previous.context("No previous version")?;
        let candidate = Candidate::prepare(
            self,
            owner,
            target.app,
            Some(old),
            Input::Archive(previous),
            extra_ctx,
        )
        .await?;
        match candidate.install(self).await? {
            Attempt::Installed(app) => Ok(app),
            Attempt::RecordsChanged => {
                anyhow::bail!("App changed. Open its latest version.")
            }
        }
    }

    /// Re-render an installed app in memory against a live harness context
    /// without persisting to disk or changing `Installed.version`.
    pub(crate) async fn live_render_app(
        &self,
        owner: AgentId,
        id: &AppId,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<(Revision, ViewVersion, View)> {
        let app = self.current(owner, id).await?.context("Unknown app")?;
        let code = self.app_code(app.code).await?;
        let view =
            Runtime::with_ctx(self.0.clock.as_ref(), code.as_ref(), extra_ctx)
                .render(&app.data)
                .await?;
        Ok((app.code, app.version, view))
    }

    /// Export the records that produced the selected view. The app
    /// cannot choose a file path or commit changes in this operation.
    pub async fn export_app(
        &self,
        owner: AgentId,
        export: Export,
    ) -> anyhow::Result<Sheet> {
        self.export_app_with_ctx(owner, export, None, Map::new())
            .await
    }

    pub(crate) async fn export_app_with_ctx(
        &self,
        owner: AgentId,
        export: Export,
        live_override: Option<(ViewVersion, &View)>,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<Sheet> {
        let (old, active_view) = match live_override {
            Some((data_version, live_view)) => {
                let target = Target {
                    app: export.target.app.clone(),
                    version: data_version,
                };
                (self.selected(owner, &target).await?, Some(live_view))
            }
            None => (self.selected(owner, &export.target).await?, None),
        };
        let view_ref = active_view.unwrap_or(&old.view);
        let (action, args) = view_ref
            .page(export.page)
            .and_then(|page| {
                page.downloads().nth(usize::from(export.download.get() - 1))
            })
            .context("Unknown export")?;
        let code = self.app_code(old.code).await?;
        let input = json!({"data":old.data, "action":action, "args":args});
        let sheet =
            Runtime::with_ctx(self.0.clock.as_ref(), code.as_ref(), extra_ctx)
                .run(
                    r#"
            local p = input.payload
            return require("app").export(p.data, p.action, p.args, input.ctx)
        "#,
                    input,
                )
                .await?;
        serde_json::from_value(sheet).context("Invalid table for export")
    }

    /// Phase 1 of an app submission: validate target, run pure `update(...)`,
    /// and return the planned data + validated effects without committing yet.
    pub(crate) async fn plan_submit_app(
        &self,
        owner: AgentId,
        submit: &Submit,
        step: Option<Step>,
        live_override: Option<(ViewVersion, &View)>,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<PlannedSubmit> {
        let (old, persisted_target, active_view) = match live_override {
            Some((data_version, live_view)) => {
                let target = Target {
                    app: submit.target.app.clone(),
                    version: data_version,
                };
                let old = self.selected(owner, &target).await?;
                (old, target, Some(live_view))
            }
            None => {
                let old = self.selected(owner, &submit.target).await?;
                (old, submit.target.clone(), None)
            }
        };
        let input = match active_view {
            Some(view) => old.intent_with_view(view, submit)?,
            None => old.intent(submit)?,
        };
        let code = self.app_code(old.code).await?;
        let runtime =
            Runtime::with_ctx(self.0.clock.as_ref(), code.as_ref(), extra_ctx);
        let (data, effects) = runtime.update(input).await?;
        let seen = active_view.unwrap_or(&old.view).clone();
        let page = seen.page(submit.page).context("Unknown app page")?;
        Ok(PlannedSubmit {
            target: persisted_target,
            code: old.code,
            data,
            effects,
            press: Press {
                page: page.title.clone(),
                step,
                seen,
            },
        })
    }

    /// Phase 2 of an app submission: render the updated data with fresh
    /// post-effect harness context and commit atomically.
    pub(crate) async fn finish_submit_app(
        &self,
        owner: AgentId,
        planned: PlannedSubmit,
        post_ctx: Map<String, Value>,
    ) -> anyhow::Result<(App, Vec<Place>)> {
        let code = self.app_code(planned.code).await?;
        let runtime =
            Runtime::with_ctx(self.0.clock.as_ref(), code.as_ref(), post_ctx);
        let view = runtime.render(&planned.data).await?;
        self.commit_view(
            owner,
            planned.target,
            planned.data,
            view,
            Some(planned.press),
        )
        .await
    }

    pub async fn submit_app(
        &self,
        owner: AgentId,
        submit: Submit,
        step: Option<Step>,
    ) -> anyhow::Result<App> {
        let planned = self
            .plan_submit_app(owner, &submit, step, None, Map::new())
            .await?;
        ensure!(
            planned.effects.is_empty(),
            "App effects require the host runtime"
        );
        let (app, _) =
            self.finish_submit_app(owner, planned, Map::new()).await?;
        Ok(app)
    }

    async fn app_code(
        &self,
        revision: Revision,
    ) -> anyhow::Result<Arc<dyn CompiledPackage>> {
        Ok(Package::<Files<Application>>::open(self, revision)
            .await?
            .compile(self.sandbox()?.luau)
            .await?
            .stage)
    }

    pub(crate) async fn refresh_daily(
        &self,
        owner: AgentId,
    ) -> anyhow::Result<()> {
        let due: Vec<_> = self
            .0
            .apps
            .read(owner, |apps| {
                apps.iter()
                    .filter(|(_, app)| app.view.daily())
                    .map(|(id, app)| (id.clone(), app.clone()))
                    .collect()
            })
            .await?;
        // A broken app must not prevent another app from updating.
        let mut result = Ok(());
        for (id, app) in due {
            if let Err(error) = self.refresh_view(owner, id.clone(), app).await
            {
                result = Err(error.context(format!("app {}", id.as_str())));
            }
        }
        result
    }

    async fn refresh_view(
        &self,
        owner: AgentId,
        id: AppId,
        app: Installed,
    ) -> anyhow::Result<()> {
        let code = self.app_code(app.code).await?;
        let view = Runtime::new(self.0.clock.as_ref(), code.as_ref())
            .render(&app.data)
            .await?;
        if view != app.view {
            let target = Target {
                app: id,
                version: app.version,
            };
            self.commit_view(owner, target, app.data, view, None)
                .await?;
        }
        Ok(())
    }

    /// Interactions and daily refreshes can only replace the records and
    /// view attached to the exact target they rendered. They cannot install code.
    async fn commit_view(
        &self,
        owner: AgentId,
        target: Target,
        data: Data,
        view: View,
        press: Option<Press>,
    ) -> anyhow::Result<(App, Vec<Place>)> {
        let registry = self.clone();
        let at = self.0.clock.now();
        let slot = registry.0.apps.slot(owner);
        slot.publish(async move {
            let result = registry
                .0
                .apps
                .transact(owner, |apps| {
                    let app = apps
                        .get_mut(&target.app)
                        .filter(|a| a.version == target.version)
                        .context("App changed. Open its latest version.")?;
                    let mut records = Vec::new();
                    if let Some(Press { page, step, seen }) = press {
                        records = app.seen.press(&seen, &view, &page);
                        // A step leads to its page even when it changed no
                        // record. A person's press only takes a record
                        // over from an agent.
                        if step.is_some() || !records.is_empty() {
                            app.changes.push(Change {
                                at,
                                page,
                                step,
                                records: records.clone(),
                            });
                        }
                        let old = app.changes.len().saturating_sub(MAX_CHANGES);
                        app.changes.drain(..old);
                    } else {
                        app.seen.note(&view);
                    }
                    app.data = data;
                    app.view = view;
                    app.version = ViewVersion::fresh();
                    Ok((app.public(&target.app), records))
                })
                .await?;
            (registry.0.refresh)();
            Ok(result)
        })
        .await
    }
}

#[cfg(test)]
pub(super) mod tests;
