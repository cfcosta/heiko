//! An owner has a collection of apps. Code lives in the same immutable
//! package archive as agent definitions. The live selection, data and
//! rendered view change in one transaction, after all Luau has returned.

use std::{
    collections::BTreeMap,
    sync::{Arc, atomic::Ordering},
};

use anyhow::{Context, ensure};
use heiko_ui_plugin::{
    agents::{
        AgentId,
        Directory,
        apps::{App, AppId, Edition, Publish, Submit, Target, View},
    },
    luau::{CompiledPackage, MANIFEST, Manifest, Root},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    DESCRIBE_LIMIT,
    Registry,
    Rejection,
    Revision,
    Source,
    package::Package,
};

const APP: Root = Root {
    entry: "src/app.luau",
    module: "app",
    subject: "_app",
};

// Keep a single agent's catalog bounded even if authored code returns
// a giant view. The model and source never travel in the UI catalog.
const MAX_APPS: usize = 12;
const MAX_VIEW: usize = 32 * 1024;
const MAX_DATA: usize = 256 * 1024;
const MAX_SOURCE: usize = 256 * 1024;

pub(super) type Collection = BTreeMap<AppId, Installed>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Installed {
    code: Revision,
    previous: Option<Revision>,
    edition: Edition,
    installation: Edition,
    data: Data,
    view: View,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Value")]
struct Data(Value);

impl TryFrom<Value> for Data {
    type Error = &'static str;
    fn try_from(value: Value) -> Result<Self, Self::Error> {
        if !(value.is_object() || value.is_array()) {
            return Err("An app must return a table of data");
        }
        if value.to_string().len() > MAX_DATA {
            return Err("The app data exceeds 256 KiB");
        }
        Ok(Self(value))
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

fn source(id: &AppId, mut files: Source) -> anyhow::Result<Package<Source>> {
    ensure!(files.contains_key(APP.entry), "Include src/app.luau");
    ensure!(
        files.len() <= 32
            && files.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>()
                <= MAX_SOURCE,
        "Use at most 32 files and 256 KiB"
    );
    for path in files.keys() {
        let module = path
            .strip_prefix("src/")
            .or_else(|| path.strip_prefix("tests/"))
            .and_then(|path| path.strip_suffix(".luau"))
            .context("Use src/<module>.luau or tests/<suite>.luau")?;
        ensure!(
            !module.is_empty()
                && module.len() <= 80
                && module
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric()
                        || matches!(b, b'_' | b'-')),
            "Invalid module name {module}"
        );
    }
    files.insert(
        MANIFEST.into(),
        Manifest::text(id.as_str(), "An agent application."),
    );
    Package::new(files)
}

/// One interaction samples the host clock once, even if rendering the
/// new state takes it across midnight. Each call runs in a fresh VM.
struct Runtime<'a> {
    code: &'a dyn CompiledPackage,
    today: String,
}

impl<'a> Runtime<'a> {
    fn new(registry: &Registry, code: &'a dyn CompiledPackage) -> Self {
        let clock = registry.0.clock.as_ref();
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
                &self.code.manifest().name,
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
            return app.view(input.payload, input.ctx)
        "#,data.0.clone()).await?;
        ensure!(
            value.to_string().len() <= MAX_VIEW,
            "The rendered app exceeds 32 KiB"
        );
        serde_json::from_value(value).context("Invalid app view")
    }
}

fn rejected(failure: Rejection) -> anyhow::Error {
    let test = failure.tests.iter().find(|t| !t.passed);
    match test {
        Some(t) => anyhow::anyhow!(
            "{}: {}: {}",
            failure.error,
            t.name,
            t.error.as_deref().unwrap_or("test failed")
        ),
        None => anyhow::Error::msg(failure.error),
    }
}

impl Registry {
    pub(crate) async fn app_command(
        &self,
        owner: AgentId,
        request: heiko_ui_plugin::agents::apps::Command,
    ) -> anyhow::Result<Value> {
        use heiko_ui_plugin::agents::apps::Command;
        let response = match request {
            Command::List {} => {
                let apps = self.apps(owner).await?;
                return Ok(Value::Array(
                    apps.into_iter()
                        .map(|app| {
                            json!({
                                "target": app.target,
                                "title": app.view.title(),
                                "can_revert": app.can_revert,
                            })
                        })
                        .collect(),
                ));
            }
            Command::Read { app } => return self.read_app(owner, &app).await,
            Command::Publish(publish) => {
                self.publish_app(owner, publish).await?
            }
            Command::Press(submit) => self.submit_app(owner, submit).await?,
            Command::Revert(target) => self.revert_app(owner, target).await?,
        };
        Ok(json!(response))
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

    pub async fn read_app(
        &self,
        owner: AgentId,
        id: &AppId,
    ) -> anyhow::Result<Value> {
        let app = self.current(owner, id).await?.context("Unknown app")?;
        let mut files = Package::open(self, app.code).await?.stage;
        files.remove(MANIFEST);
        Ok(json!({"app":app.public(id),"files":files,"data":app.data}))
    }

    pub async fn publish_app(
        &self,
        owner: AgentId,
        request: Publish,
    ) -> anyhow::Result<App> {
        let Publish { app, base, files } = request;
        let old = self.current(owner, &app).await?;
        ensure!(
            base == old.as_ref().map(|a| a.edition),
            "App changed. Read it before replacing it."
        );
        let package = source(&app, files)?;
        self.activate(owner, app, old, package).await
    }

    pub async fn revert_app(
        &self,
        owner: AgentId,
        target: Target,
    ) -> anyhow::Result<App> {
        let old = self.selected(owner, &target).await?;
        let previous = old.previous.context("No previous version")?;
        let package = Package::open(self, previous).await?;
        self.activate(owner, target.app, Some(old), package).await
    }

    async fn activate(
        &self,
        owner: AgentId,
        id: AppId,
        old: Option<Installed>,
        source: Package<Source>,
    ) -> anyhow::Result<App> {
        let tested = source
            .compile(self, APP)
            .await
            .map_err(rejected)?
            .test()
            .await
            .map_err(rejected)?;
        let runtime = Runtime::new(self, tested.stage.code.as_ref());
        let revision = tested.revision();
        let base = old.as_ref().map(|a| a.edition);
        let (previous, data) = match old {
            Some(app) => {
                ensure!(
                    app.code != revision,
                    "This program is already installed"
                );
                (Some(app.code), app.data)
            }
            None => (
                None,
                runtime
                    .data(
                        r#"return require("app").init(input.ctx)"#,
                        Value::Null,
                    )
                    .await?,
            ),
        };
        let view = runtime.render(&data).await?;
        tested.save(self).await?;
        self.publish(
            owner,
            id,
            base,
            Installed {
                code: revision,
                previous,
                edition: Edition::fresh(),
                installation: Edition::fresh(),
                data,
                view,
            },
        )
        .await
    }

    pub async fn submit_app(
        &self,
        owner: AgentId,
        submit: Submit,
    ) -> anyhow::Result<App> {
        let mut old = self.selected(owner, &submit.target).await?;
        let input = old.intent(&submit)?;
        let code = self.app_code(old.code).await?;
        let runtime = Runtime::new(self, code.as_ref());
        old.data = runtime.data(r#"
            local p = input.payload
            return require("app").update(p.data, p.action, p.args, p.fields, input.ctx)
        "#,input).await?;
        old.view = runtime.render(&old.data).await?;
        old.edition = Edition::fresh();
        self.publish(owner, submit.target.app, Some(submit.target.version), old)
            .await
    }

    async fn app_code(
        &self,
        revision: Revision,
    ) -> anyhow::Result<Arc<dyn CompiledPackage>> {
        Ok(Package::open(self, revision)
            .await?
            .compile(self, APP)
            .await
            .map_err(rejected)?
            .stage)
    }

    /// Refresh on first service tick and at a change of local day. No
    /// model, chat, or timer is created on behalf of a rendered view.
    pub(crate) fn new_app_day(&self, now: i64) -> bool {
        let day = crate::clock::midnight(self.0.clock.as_ref(), now);
        self.0.app_day.swap(day, Ordering::Relaxed) != day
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
        for (id, app) in due {
            if let Err(error) = self.refresh_view(owner, id.clone(), app).await
            {
                eprintln!("{owner} app {}: {error:#}", id.as_str());
            }
        }
        Ok(())
    }

    async fn refresh_view(
        &self,
        owner: AgentId,
        id: AppId,
        mut app: Installed,
    ) -> anyhow::Result<()> {
        let code = self.app_code(app.code).await?;
        let view = Runtime::new(self, code.as_ref()).render(&app.data).await?;
        if view != app.view {
            let previous = app.edition;
            app.edition = Edition::fresh();
            app.view = view;
            self.publish(owner, id, Some(previous), app).await?;
        }
        Ok(())
    }

    async fn publish(
        &self,
        owner: AgentId,
        id: AppId,
        base: Option<Edition>,
        next: Installed,
    ) -> anyhow::Result<App> {
        let registry = self.clone();
        // Finish the durable selection and refresh even if the caller goes away.
        tokio::spawn(async move {
            let app = registry
                .0
                .apps
                .transact(owner, move |apps| {
                    ensure!(
                        apps.get(&id).map(|a| a.edition) == base,
                        "App changed during this operation. Read it again."
                    );
                    ensure!(
                        base.is_some() || apps.len() < MAX_APPS,
                        "This agent already has 12 apps"
                    );
                    let public = next.public(&id);
                    apps.insert(id, next);
                    Ok(public)
                })
                .await?;
            (registry.0.refresh)();
            Ok(app)
        })
        .await?
    }
}
