//! An owner has a collection of apps. Code lives in the same immutable
//! package archive as agent definitions. The live selection, data and
//! rendered view change in one transaction, after all Luau has returned.

use std::{collections::BTreeMap, sync::Arc};

use anyhow::{Context, ensure};
use heiko_ui_plugin::{
    agents::{
        AgentId,
        Directory,
        apps::{
            App,
            AppId,
            AppRevision,
            AppValue,
            Edition,
            Export,
            Label,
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
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    DESCRIBE_LIMIT,
    Registry,
    Revision,
    package::{Package, Passed},
    workspace::{Activation, Saved},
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
    edition: ViewVersion,
    pub(super) installation: Edition,
    data: Data,
    view: View,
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
                version: self.edition,
            },
            view: self.view.clone(),
            installation: self.installation,
            can_revert: self.previous.is_some(),
        }
    }

    fn intent(&self, submit: &Submit) -> anyhow::Result<Value> {
        let page = self.view.page(submit.page).context("Unknown app page")?;
        let (action, args) = page
            .buttons()
            .nth(usize::from(submit.button.get() - 1))
            .context("Unknown app button")?;
        let mut fields: BTreeMap<_, _> = page
            .inputs()
            .map(|field| (field.id.as_str(), &field.initial))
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
}

/// One interaction samples the host clock once, even if rendering the
/// new state takes it across midnight. Each call runs in a fresh VM.
struct Runtime<'a> {
    code: &'a dyn CompiledPackage,
    today: String,
}

impl<'a> Runtime<'a> {
    fn new(
        clock: &dyn crate::clock::Clock,
        code: &'a dyn CompiledPackage,
    ) -> Self {
        Self {
            code,
            today: crate::clock::day(clock, clock.now()),
        }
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
                json!({"payload":input,"ctx":{"today":self.today}}),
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Proposal {
    code: Revision,
    pub(crate) summary: Label,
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
    ) -> anyhow::Result<Self> {
        let package = source.compile(sandbox.luau).await?.test(()).await?;
        let runtime = Runtime::new(sandbox.clock, package.stage.code.as_ref());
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
        let trial = Trial::run(self, None, Package::new(files)?)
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

/// Only an owner's candidate has a publication path. A teammate's
/// proposal or an offline test can produce a Trial, never a Candidate.
struct Candidate {
    owner: AgentId,
    id: AppId,
    base: Option<(ViewVersion, Revision)>,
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
        source: Activation<Application>,
    ) -> anyhow::Result<Self> {
        let package = source.package(registry).await?;
        let (base, data) =
            old.map(|app| ((app.edition, app.code), app.data)).unzip();
        let trial = Trial::run(registry.sandbox()?, data, package).await?;
        Ok(Self {
            owner,
            id,
            base,
            trial,
            source,
        })
    }

    async fn install(self, registry: &Registry) -> anyhow::Result<Attempt> {
        let Self {
            owner,
            id,
            base,
            trial,
            source,
        } = self;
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
                .read(owner, |apps| apps.get(&id).map(|app| app.edition))
                .await?;
            if version != current {
                return Ok(Attempt::RecordsChanged);
            }
            let next = Installed {
                code,
                previous,
                edition: ViewVersion::fresh(),
                installation: Edition::fresh(),
                data: trial.data,
                view: trial.view,
            };
            let (app, _) = registry
                .0
                .apps
                .stage(owner, move |apps| {
                    ensure!(
                        previous.is_some() || apps.len() < MAX_APPS,
                        "This agent already has 12 apps"
                    );
                    let public = next.public(&id);
                    apps.insert(id.clone(), next);
                    Ok((public, async move {
                        match source {
                            Activation::Saved(saved) => {
                                saved.read(host).await.map(drop)
                            }
                            Activation::Restore(_) => {
                                host.restore_app(owner, id, previous, code)
                                    .await
                            }
                        }
                    }))
                })
                .await?;
            (registry.0.refresh)();
            Ok(Attempt::Installed(app))
        })
        .await
    }
}

impl Registry {
    pub(crate) async fn preview_app(
        &self,
        owner: AgentId,
        request: AppRevision,
    ) -> anyhow::Result<Value> {
        Ok(self.candidate(owner, request).await?.trial.preview())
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
        summary: Label,
    ) -> anyhow::Result<Proposal> {
        let source = Package::new(files)?;
        ensure!(
            source.revision() != share.code,
            "The proposed code is unchanged"
        );
        let trial = Trial::run(self.sandbox()?, None, source).await?;
        trial.package.save(self).await?;
        Ok(Proposal {
            code: trial.package.revision(),
            summary,
        })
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
            target.version == app.edition,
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
            version: app.edition,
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
                apps.get(&target.app).map(|app| app.edition)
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
        Ok(json!({"app":app.public(id),"files":files,"data":app.data}))
    }

    async fn candidate(
        &self,
        owner: AgentId,
        request: AppRevision,
    ) -> anyhow::Result<Candidate> {
        let AppRevision { app, stamp } = request;
        let old = self.current(owner, &app).await?;
        let base = old.as_ref().map(|a| a.installation);
        let source =
            Activation::Saved(Saved::new(owner, app.clone(), base, stamp));
        Candidate::prepare(self, owner, app, old, source).await
    }

    pub async fn publish_app(
        &self,
        owner: AgentId,
        request: AppRevision,
    ) -> anyhow::Result<App> {
        // Reopen the same stamp on every attempt. Record edits can be
        // retried but a new activation or draft will fail the next read.
        for _ in 0..3 {
            let candidate = self.candidate(owner, request.clone()).await?;
            if let Attempt::Installed(app) = candidate.install(self).await? {
                return Ok(app);
            }
        }
        anyhow::bail!(
            "The app's records keep changing. Publish again when editing slows down."
        )
    }

    pub async fn revert_app(
        &self,
        owner: AgentId,
        target: Target,
    ) -> anyhow::Result<App> {
        let old = self.selected(owner, &target).await?;
        let previous = old.previous.context("No previous version")?;
        let candidate = Candidate::prepare(
            self,
            owner,
            target.app,
            Some(old),
            Activation::Restore(previous),
        )
        .await?;
        match candidate.install(self).await? {
            Attempt::Installed(app) => Ok(app),
            Attempt::RecordsChanged => {
                anyhow::bail!("App changed. Open its latest version.")
            }
        }
    }

    /// Export the records that produced the selected view. The app
    /// cannot choose a file path or commit changes in this operation.
    pub async fn export_app(
        &self,
        owner: AgentId,
        export: Export,
    ) -> anyhow::Result<Sheet> {
        let old = self.selected(owner, &export.target).await?;
        let (action, args) = old
            .view
            .page(export.page)
            .and_then(|page| {
                page.downloads().nth(usize::from(export.download.get() - 1))
            })
            .context("Unknown export")?;
        let code = self.app_code(old.code).await?;
        let input = json!({"data":old.data, "action":action, "args":args});
        let sheet = Runtime::new(self.0.clock.as_ref(), code.as_ref())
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

    pub async fn submit_app(
        &self,
        owner: AgentId,
        submit: Submit,
    ) -> anyhow::Result<App> {
        let mut old = self.selected(owner, &submit.target).await?;
        let input = old.intent(&submit)?;
        let code = self.app_code(old.code).await?;
        let runtime = Runtime::new(self.0.clock.as_ref(), code.as_ref());
        old.data = runtime.data(r#"
            local p = input.payload
            return require("app").update(p.data, p.action, p.args, p.fields, input.ctx)
        "#,input).await?;
        old.view = runtime.render(&old.data).await?;
        self.commit_view(owner, submit.target, old.data, old.view)
            .await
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
                version: app.edition,
            };
            self.commit_view(owner, target, app.data, view).await?;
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
    ) -> anyhow::Result<App> {
        let registry = self.clone();
        let slot = registry.0.apps.slot(owner);
        slot.publish(async move {
            let app = registry
                .0
                .apps
                .transact(owner, |apps| {
                    let app = apps
                        .get_mut(&target.app)
                        .filter(|a| a.edition == target.version)
                        .context("App changed. Open its latest version.")?;
                    app.data = data;
                    app.view = view;
                    app.edition = ViewVersion::fresh();
                    Ok(app.public(&target.app))
                })
                .await?;
            (registry.0.refresh)();
            Ok(app)
        })
        .await
    }
}

#[cfg(test)]
pub(super) mod tests;
