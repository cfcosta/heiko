//! The apps of heiko, which every agent can change (ADR 0096). Code lives in
//! the same immutable package archive as agent definitions. The live
//! selection, data and rendered view of an app change in one transaction,
//! after all Luau has returned.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use anyhow::{Context, ensure};
use heiko_ui_plugin::{
    agents::{
        AgentId,
        apps::{
            App,
            AppEffect,
            AppId,
            AppRevision,
            AppValue,
            Change,
            Edited,
            Edition,
            Editor,
            Export,
            Label,
            MAX_CHANGES,
            MAX_EFFECTS,
            Place,
            Seen,
            Sheet,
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
    workspace::{Activation, Input, Unpublished},
};
use crate::state::Documents;

// Keep the catalog bounded even if authored code returns a giant view. The
// model and source never travel in the UI catalog.
pub(super) const MAX_APPS: usize = 50;
const MAX_VIEW: usize = 32 * 1024;
const MAX_DATA: usize = 256 * 1024;

/// Every installed app, each in a document with a lock of its own.
pub(super) struct Shelf {
    dir: PathBuf,
    documents: Documents<Option<Installed>, AppId>,
    known: tokio::sync::OnceCell<Mutex<BTreeSet<AppId>>>,
}

impl std::ops::Deref for Shelf {
    type Target = Documents<Option<Installed>, AppId>;
    fn deref(&self) -> &Self::Target {
        &self.documents
    }
}

impl Shelf {
    pub(super) fn at(dir: PathBuf) -> Self {
        Self {
            documents: Documents::at(dir.clone()),
            dir,
            known: Default::default(),
        }
    }

    /// An app that cannot be read is named once in the log. The others stay.
    async fn known(&self) -> anyhow::Result<&Mutex<BTreeSet<AppId>>> {
        self.known
            .get_or_try_init(|| async {
                let mut ids = BTreeSet::new();
                let mut files = match tokio::fs::read_dir(&self.dir).await {
                    Ok(files) => files,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::NotFound =>
                    {
                        return Ok(Mutex::new(ids));
                    }
                    Err(error) => return Err(error.into()),
                };
                while let Some(file) = files.next_entry().await? {
                    let name = file.file_name();
                    let Some(id) = name
                        .to_str()
                        .and_then(|name| name.strip_suffix(".json"))
                        .and_then(|id| AppId::try_from(id.to_owned()).ok())
                    else {
                        continue;
                    };
                    match self.read(id.clone(), Option::is_some).await {
                        Ok(true) => drop(ids.insert(id)),
                        Ok(false) => {}
                        Err(error) => eprintln!(
                            "{}: cannot open the app {id}: {error:#}",
                            crate::NAME
                        ),
                    }
                }
                Ok(Mutex::new(ids))
            })
            .await
    }

    pub(super) async fn ids(&self) -> anyhow::Result<Vec<AppId>> {
        let known = self.known().await?.lock().expect("not poisoned");
        Ok(known.iter().cloned().collect())
    }

    /// Two first publications cannot both take the last place.
    async fn claim(&self, id: &AppId) -> anyhow::Result<()> {
        let mut known = self.known().await?.lock().expect("not poisoned");
        ensure!(
            known.contains(id) || known.len() < MAX_APPS,
            "heiko already has {MAX_APPS} apps"
        );
        known.insert(id.clone());
        Ok(())
    }

    /// Gives the place back when the publication failed.
    async fn settle(&self, id: &AppId) -> anyhow::Result<()> {
        if !self.read(id.clone(), Option::is_some).await? {
            let known = self.known().await?;
            known.lock().expect("not poisoned").remove(id);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Installed {
    code: Revision,
    previous: Option<Revision>,
    version: ViewVersion,
    pub(super) installation: Edition,
    made_by: AgentId,
    edited: Edited,
    data: Data,
    view: View,
    /// The last presses, oldest first. They outlive a new program, as the
    /// records do.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    changes: Vec<Change>,
    #[serde(default)]
    seen: Seen,
    /// The MCP servers it asked for, and whether the person allowed each.
    /// A new program keeps them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    servers: BTreeMap<String, bool>,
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
            made_by: self.made_by,
            edited: self.edited.clone(),
            changes: self.changes.clone(),
            servers: self.servers.clone(),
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

/// The app as an agent reads it. Who made it is in the list of apps, by
/// name, and the presses it remembers are for the person's window.
pub(crate) fn published(app: &App) -> Value {
    json!({
        "target": app.target,
        "installation": app.installation,
        "view": app.view,
        "can_revert": app.can_revert,
    })
}

/// An offline test can produce a Trial, never a Candidate.
struct Candidate {
    base: Option<(ViewVersion, Revision)>,
    made_by: AgentId,
    changes: Vec<Change>,
    trial: Trial,
    source: Activation<Application>,
    by: Editor,
}

enum Attempt {
    Installed(Box<App>),
    RecordsChanged,
}

impl Candidate {
    async fn prepare(
        registry: &Registry,
        by: Editor,
        id: AppId,
        old: Option<Installed>,
        input: Input,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<Self> {
        let made_by = old
            .as_ref()
            .map(|app| app.made_by)
            .or(by.agent())
            .context("An agent publishes an app first")?;
        let source = Activation::<Application> {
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
            made_by,
            changes,
            trial,
            source,
            by,
        })
    }

    async fn install(self, registry: &Registry) -> anyhow::Result<Attempt> {
        let Self {
            base,
            made_by,
            changes,
            trial,
            source,
            by,
        } = self;
        let id = source.key.clone();
        let edited = Edited {
            at: registry.0.clock.now(),
            by,
            undo: matches!(source.input, Input::Archive(..)),
        };
        let (version, previous) = base.unzip();
        let code = trial.package.revision();
        ensure!(previous != Some(code), "This program is already installed");
        trial.package.save(registry).await?;
        let registry = registry.clone();
        let slot = registry.0.apps.slot(id.clone());
        slot.publish(async move {
            let host = &registry;
            // The app's lock serializes all view and source commits. A
            // concurrent edit must be rendered again, never overwritten.
            let current = registry
                .0
                .apps
                .read(id.clone(), |app| {
                    app.as_ref().map(|app| (app.installation, app.version))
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
            let mut next = Installed {
                code,
                previous,
                version: ViewVersion::fresh(),
                installation: Edition::fresh(),
                made_by,
                edited,
                data: trial.data,
                // Another program may draw the same record otherwise.
                seen: Seen::of(&trial.view),
                view: trial.view,
                changes,
                servers: BTreeMap::new(),
            };
            registry.0.apps.claim(&id).await?;
            let staged = registry
                .0
                .apps
                .stage(id.clone(), move |app| {
                    // The person can decide on a server while this runs.
                    if let Some(old) = app.as_mut() {
                        next.servers = std::mem::take(&mut old.servers);
                    }
                    let public = next.public(&source.key);
                    *app = Some(next);
                    Ok((public, source.commit(host, previous)))
                })
                .await;
            registry.0.apps.settle(&id).await?;
            let (app, _) = staged?;
            (registry.0.refresh)();
            Ok(Attempt::Installed(Box::new(app)))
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
    by: Editor,
    seen: View,
}

impl Registry {
    pub(crate) async fn preview_app_with_ctx(
        &self,
        by: Editor,
        request: AppRevision,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<Value> {
        Ok(self
            .candidate(by, request, extra_ctx)
            .await?
            .trial
            .preview())
    }

    async fn modules(
        &self,
        code: Revision,
    ) -> anyhow::Result<Files<Application>> {
        Ok(Package::open(self, code).await?.stage)
    }

    pub async fn apps(&self) -> anyhow::Result<Vec<App>> {
        let mut apps = Vec::new();
        for id in self.0.apps.ids().await? {
            let public = |app: &Option<Installed>| {
                app.as_ref().map(|app| app.public(&id))
            };
            apps.extend(self.0.apps.read(id.clone(), public).await?);
        }
        Ok(apps)
    }

    /// One app as the interface gets it, or none without it.
    pub async fn app(&self, id: &AppId) -> anyhow::Result<Option<App>> {
        Ok(self.current(id).await?.map(|app| app.public(id)))
    }

    async fn current(&self, id: &AppId) -> anyhow::Result<Option<Installed>> {
        self.0.apps.read(id.clone(), Option::clone).await
    }

    async fn selected(&self, target: &Target) -> anyhow::Result<Installed> {
        let app = self.current(&target.app).await?.context("Unknown app")?;
        ensure!(
            target.version == app.version,
            "App changed. Open its latest version."
        );
        Ok(app)
    }

    /// Neither test nor live polls can act on the app or obtain any of its
    /// source files.
    pub(crate) async fn poll_app(&self, id: &AppId) -> Result<Value, String> {
        self.observe_app(id).await.map(|(sample, _)| sample)
    }

    pub(super) async fn observe_app(
        &self,
        id: &AppId,
    ) -> Result<(Value, Target), String> {
        let app = self
            .0
            .apps
            .snapshot(id.clone())
            .await
            .map_err(|_| "Cannot read the app's records".to_owned())?;
        let app = app.as_ref().as_ref().ok_or_else(|| {
            format!("Publish the {id} app before watching it.")
        })?;
        let target = Target {
            app: id.clone(),
            version: app.version,
        };
        Ok((app.data.snapshot(self.0.clock.as_ref()), target))
    }

    /// Called under the publication lock of each app, held through the inbox
    /// write.
    pub(super) async fn check_observations(
        &self,
        observed: &[Target],
    ) -> anyhow::Result<()> {
        for target in observed {
            let now = self.current(&target.app).await?;
            ensure!(
                now.is_some_and(|app| app.version == target.version),
                "App '{}' changed during testing. Publish the program again.",
                target.app.as_str()
            );
        }
        Ok(())
    }

    pub async fn read_app(&self, id: &AppId) -> anyhow::Result<Value> {
        let app = self.current(id).await?.context("Unknown app")?;
        let files = self.modules(app.code).await?;
        Ok(json!({
            "app": published(&app.public(id)),
            "files": files,
            "data": app.data,
        }))
    }

    async fn candidate(
        &self,
        by: Editor,
        request: AppRevision,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<Candidate> {
        let AppRevision { app, stamp } = request;
        let old = self.current(&app).await?;
        Candidate::prepare(self, by, app, old, Input::Draft(stamp), extra_ctx)
            .await
    }

    pub async fn publish_app(
        &self,
        by: Editor,
        request: AppRevision,
    ) -> anyhow::Result<App> {
        self.publish_app_with_ctx(by, request, Map::new()).await
    }

    pub(crate) async fn publish_app_with_ctx(
        &self,
        by: Editor,
        request: AppRevision,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<App> {
        // Reopen the same stamp on every attempt. Record edits can be
        // retried but a new activation or draft will fail the next read.
        for _ in 0..3 {
            let candidate = self
                .candidate(by.clone(), request.clone(), extra_ctx.clone())
                .await?;
            if let Attempt::Installed(app) = candidate.install(self).await? {
                return Ok(*app);
            }
        }
        anyhow::bail!(BUSY)
    }

    pub async fn revert_app(
        &self,
        by: Editor,
        target: Target,
    ) -> anyhow::Result<App> {
        self.revert_app_with_ctx(by, target, Map::new()).await
    }

    pub(crate) async fn revert_app_with_ctx(
        &self,
        by: Editor,
        target: Target,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<App> {
        let old = self.selected(&target).await?;
        let previous = old.previous.context("No previous version")?;
        let unpublished = match by {
            Editor::Person => Unpublished::Keep,
            Editor::Agent { .. } => Unpublished::Refuse,
        };
        let candidate = Candidate::prepare(
            self,
            by,
            target.app,
            Some(old),
            Input::Archive(previous, unpublished),
            extra_ctx,
        )
        .await?;
        match candidate.install(self).await? {
            Attempt::Installed(app) => Ok(*app),
            Attempt::RecordsChanged => {
                anyhow::bail!("App changed. Open its latest version.")
            }
        }
    }

    /// Re-render an installed app in memory against a live harness context
    /// without persisting to disk or changing `Installed.version`.
    pub(crate) async fn live_render_app(
        &self,
        id: &AppId,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<(Revision, ViewVersion, View)> {
        let app = self.current(id).await?.context("Unknown app")?;
        let code = self.app_code(app.code).await?;
        let view =
            Runtime::with_ctx(self.0.clock.as_ref(), code.as_ref(), extra_ctx)
                .render(&app.data)
                .await?;
        Ok((app.code, app.version, view))
    }

    /// Export the records that produced the selected view. The app
    /// cannot choose a file path or commit changes in this operation.
    pub async fn export_app(&self, export: Export) -> anyhow::Result<Sheet> {
        self.export_app_with_ctx(export, None, Map::new()).await
    }

    pub(crate) async fn export_app_with_ctx(
        &self,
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
                (self.selected(&target).await?, Some(live_view))
            }
            None => (self.selected(&export.target).await?, None),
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
        submit: &Submit,
        by: Editor,
        live_override: Option<(ViewVersion, &View)>,
        extra_ctx: Map<String, Value>,
    ) -> anyhow::Result<PlannedSubmit> {
        let (old, persisted_target, active_view) = match live_override {
            Some((data_version, live_view)) => {
                let target = Target {
                    app: submit.target.app.clone(),
                    version: data_version,
                };
                let old = self.selected(&target).await?;
                (old, target, Some(live_view))
            }
            None => {
                let old = self.selected(&submit.target).await?;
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
                by,
                seen,
            },
        })
    }

    /// Phase 2 of an app submission: render the updated data with fresh
    /// post-effect harness context and commit atomically.
    pub(crate) async fn finish_submit_app(
        &self,
        planned: PlannedSubmit,
        post_ctx: Map<String, Value>,
    ) -> anyhow::Result<(App, Vec<Place>)> {
        let code = self.app_code(planned.code).await?;
        let runtime =
            Runtime::with_ctx(self.0.clock.as_ref(), code.as_ref(), post_ctx);
        let view = runtime.render(&planned.data).await?;
        self.commit_view(
            planned.target,
            planned.data,
            view,
            Some(planned.press),
        )
        .await
    }

    pub async fn submit_app(
        &self,
        submit: Submit,
        by: Editor,
    ) -> anyhow::Result<App> {
        let planned =
            self.plan_submit_app(&submit, by, None, Map::new()).await?;
        ensure!(
            planned.effects.is_empty(),
            "App effects require the host runtime"
        );
        let (app, _) = self.finish_submit_app(planned, Map::new()).await?;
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

    pub(crate) async fn app_ids(&self) -> anyhow::Result<Vec<AppId>> {
        self.0.apps.ids().await
    }

    /// Keeps the person's word on one MCP server, and `None` forgets that
    /// the app asked.
    pub(crate) async fn set_server(
        &self,
        id: AppId,
        server: String,
        allow: Option<bool>,
    ) -> anyhow::Result<()> {
        self.edit_servers(id, move |servers| {
            match allow {
                Some(allow) => servers.insert(server, allow),
                None => servers.remove(&server),
            };
        })
        .await
    }

    /// The app tried to use a server that the person has not allowed.
    pub(crate) async fn want_server(
        &self,
        id: AppId,
        server: String,
    ) -> anyhow::Result<()> {
        self.edit_servers(id, move |servers| {
            servers.entry(server).or_insert(false);
        })
        .await
    }

    async fn edit_servers(
        &self,
        id: AppId,
        edit: impl FnOnce(&mut BTreeMap<String, bool>) + Send,
    ) -> anyhow::Result<()> {
        self.0
            .apps
            .transact(id, |app| {
                let app = app.as_mut().context("Unknown app")?;
                edit(&mut app.servers);
                ensure!(app.servers.len() <= 32, "Too many MCP servers");
                Ok(())
            })
            .await?;
        (self.0.refresh)();
        Ok(())
    }

    /// Draws the app again on a new day, if its view depends on the date.
    pub(crate) async fn refresh_daily(&self, id: AppId) -> anyhow::Result<()> {
        let Some(app) = self.current(&id).await?.filter(|a| a.view.daily())
        else {
            return Ok(());
        };
        let code = self.app_code(app.code).await?;
        let view = Runtime::new(self.0.clock.as_ref(), code.as_ref())
            .render(&app.data)
            .await?;
        if view != app.view {
            let target = Target {
                app: id,
                version: app.version,
            };
            self.commit_view(target, app.data, view, None).await?;
        }
        Ok(())
    }

    /// Interactions and daily refreshes can only replace the records and
    /// view attached to the exact target they rendered. They cannot install code.
    async fn commit_view(
        &self,
        target: Target,
        data: Data,
        view: View,
        press: Option<Press>,
    ) -> anyhow::Result<(App, Vec<Place>)> {
        let registry = self.clone();
        let at = self.0.clock.now();
        let id = target.app;
        let slot = registry.0.apps.slot(id.clone());
        slot.publish(async move {
            let result = registry
                .0
                .apps
                .transact(id.clone(), |app| {
                    let app = app
                        .as_mut()
                        .filter(|a| a.version == target.version)
                        .context("App changed. Open its latest version.")?;
                    let mut records = Vec::new();
                    if let Some(Press { page, by, seen }) = press {
                        records = app.seen.press(&seen, &view, &page);
                        // A step leads to its page even when it changed no
                        // record. A person's press only takes a record
                        // over from an agent.
                        if by.step().is_some() || !records.is_empty() {
                            app.changes.push(Change {
                                at,
                                page,
                                by,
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
                    Ok((app.public(&id), records))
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
