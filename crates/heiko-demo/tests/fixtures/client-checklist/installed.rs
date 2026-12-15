//! The pinned Garden packages, real host and SQLite store used by UI tests.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_agent::agent::Agent;
use heiko_luau_plugins::Standing;
use heiko_luau_plugins_host::{
    client_fixture::PIN_FILE,
    client_pins::SchemaPins,
    packages,
    registry::Registry,
    store::{Kv, Stores},
};
use heiko_testing::scripted::ScriptedModel;
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostChannels, HostConfig},
};
use heiko_ui_client::{
    PackageId,
    contract::OfflinePolicy,
    resolve::{PublishedService, Resolutions, resolve},
};
use heiko_ui_plugin::{ProjectCtx, Services, client_services::Port, vcs::Open};
use heiko_vcs::{Identity, JjVcs};
use serde_json::json;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

pub const PROVIDER: &str = "garden-records";
pub const LAYOUT: &str = "garden-layout";
pub const SERVICE: &str = "garden-records.tasks";
pub const PROJECT: &str = "garden";
pub const MAIL: &str = "mail";
pub const INVOICE: &str = "9007199254740993";
pub const INVOICE_BASE: &str = "revision-opaque-b";

pub struct InstalledChecklist {
    pub directory: tempfile::TempDir,
    pub io: tokio::runtime::Handle,
    pub host: Arc<Host>,
    channels: Option<HostChannels>,
    pub registry: Registry,
    pub database: PathBuf,
    pub service: Port,
}

impl InstalledChecklist {
    pub fn with_port(
        offline: OfflinePolicy,
        configure_port: impl FnOnce(Port) -> Port,
    ) -> Self {
        Self::with_sources(offline, configure_port, false)
    }

    pub fn with_sources(
        offline: OfflinePolicy,
        configure_port: impl FnOnce(Port) -> Port,
        row_editor: bool,
    ) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let data = root.join("data");
        let provider = root.join("provider");
        let layout = root.join("layout");
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("heiko-demo/tests/fixtures/client-checklist");
        for (folder, files) in [
            (
                &provider,
                &[
                    "heiko.toml",
                    "src/plugin.luau",
                    "src/contract.luau",
                    "src/client.luau",
                ][..],
            ),
            (&layout, &["heiko.toml", "src/client.luau"][..]),
        ] {
            for file in files {
                let dest = folder.join(file);
                std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
                std::fs::copy(
                    fixtures.join(folder.file_name().unwrap()).join(file),
                    dest,
                )
                .unwrap();
            }
        }
        if row_editor {
            let examples =
                fixtures.join("../../../../heiko-plugin/examples/client-sdk");
            for folder in [&provider, &layout] {
                let client_src = std::fs::read_to_string(
                    examples.join("project-row-editor.luau"),
                )
                .unwrap();
                let client_src = if folder == &layout {
                    client_src.replace(
                        "title = \"Checklist\"",
                        "title = \"Alternate checklist\"",
                    )
                } else {
                    client_src
                };
                std::fs::write(folder.join("src/client.luau"), client_src)
                    .unwrap();
                std::fs::copy(
                    examples.join("stateful-edit.luau"),
                    folder.join("src/stateful-edit.luau"),
                )
                .unwrap();
            }
            std::fs::copy(
                examples.join("row-editor-contract.luau"),
                provider.join("src/contract.luau"),
            )
            .unwrap();
            let implementation = std::fs::read_to_string(
                examples.join("row-editor-provider.luau"),
            )
            .unwrap();
            std::fs::write(
                provider.join("src/plugin.luau"),
                implementation.replace("task/", "test-record/"),
            )
            .unwrap();
        }
        if offline == OfflinePolicy::Queue {
            let contract = provider.join("src/contract.luau");
            let contents = std::fs::read_to_string(&contract).unwrap();
            let updated = contents.replace(
                "returns = \"row\" }",
                "returns = \"row\", offline = \"queue\" }",
            );
            assert_ne!(updated, contents);
            std::fs::write(contract, updated).unwrap();
        }
        let export = packages::read(&provider)
            .unwrap()
            .public_contract()
            .unwrap()
            .unwrap();
        let imports = packages::read(&layout)
            .unwrap()
            .manifest
            .client
            .unwrap()
            .imports;
        let pins = resolve(
            &PackageId::new(LAYOUT),
            &[],
            &[PublishedService {
                provider: PackageId::new(PROVIDER),
                name: SERVICE.to_owned(),
                schema: export.schema.0["tasks"].clone(),
            }],
            &BTreeMap::new(),
            imports,
            &Resolutions::new(),
        )
        .unwrap();
        std::fs::write(
            layout.join(PIN_FILE),
            serde_json::to_vec(&SchemaPins::from_resolutions(&pins)).unwrap(),
        )
        .unwrap();
        std::fs::create_dir_all(layout.join("tests")).unwrap();
        std::fs::write(layout.join("tests/install.luau"), r#"
    local t = require('heiko').test
    t.case('installed checklist fixture', function() t.equal('Finish Invoice', 'Finish Invoice') end)
    "#).unwrap();

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let io = runtime.handle().clone();
        let stores = root.join("stores");
        let database = stores.join(PROVIDER).join("garden.db");
        let project = ProjectCtx {
            id: PROJECT.into(),
            name: PROJECT.to_owned(),
            repos: vec![],
        };
        let (registry, runs) = runtime.block_on(async {
            let vcs = JjVcs {
                identity: Identity::default(),
            };
            let found =
                packages::install(&provider, &data, &vcs).await.unwrap();
            let installed =
                packages::install(&layout, &data, &vcs).await.unwrap();
            assert_eq!(installed.repository, found.repository);
            let repo = heiko_ui_plugin::vcs::Vcs::open(
                &vcs,
                &found.repository,
                Open::Existing,
            )
            .await
            .unwrap();
            let registry = Registry::at(
                found.repository,
                data.join("allowed.json"),
                || {},
            )
            .with_stores(Arc::new(Stores::at(stores)));
            registry.load_built_in().await;
            registry.lists_projects(std::slice::from_ref(&project));
            registry.reload(&*repo, &installed.commit).await;
            for package in [PROVIDER, LAYOUT] {
                let review = registry
                    .overview()
                    .await
                    .plugins
                    .into_iter()
                    .find(|entry| entry.name == package)
                    .unwrap();
                let Standing::Waiting { grown } = review.standing else {
                    panic!(
                        "expected to review {package}: {:?}",
                        review.standing
                    );
                };
                if package == LAYOUT {
                    assert!(grown.contains(&format!(
                        "read {SERVICE}.list through {PROVIDER}"
                    )));
                    assert!(grown.contains(&format!(
                        "run {SERVICE}.finish through {PROVIDER}"
                    )));
                }
                registry.allow(package, &grown).await.unwrap();
                registry.reload(&*repo, &installed.commit).await;
            }
            let store = registry.stores().of(PROVIDER, PROJECT).await.unwrap();
            if row_editor {
                seed_rows(
                    &store,
                    &database,
                    "test-record/",
                    INVOICE,
                    INVOICE_BASE,
                    false,
                    true,
                )
                .await;
            } else {
                seed_checklist(
                    &store,
                    &database,
                    "test-record/",
                    INVOICE,
                    INVOICE_BASE,
                    false,
                )
                .await;
            }
            (registry, heiko_store_sqlite::memory().await.unwrap())
        });
        let projects = root.join("projects.json");
        std::fs::write(&projects, serde_json::to_vec(&json!({
            "projects": [{ "id": PROJECT, "name": PROJECT, "repos": [] }, { "id": "elsewhere", "name": "Elsewhere", "repos": [] }],
            "repos": [],
        })).unwrap()).unwrap();
        let config = HostConfig {
            credentials: Credentials::new(root.join("config")),
            model: Some("test-model".to_owned()),
            store: root.join("run.db"),
            repos: root.join("repos"),
            settings: root.join("model.json"),
            project_list: projects,
            home: Some(root.join("home")),
            services: Services::default(),
        };
        let (host, events) = Host::with_agent_no_jobs(
            runtime,
            Agent::new(ScriptedModel::new()),
            runs,
            config,
        );
        let service = configure_port(registry.client_service_port());
        let (host, channels) = host.with_service(service.clone()).drive(events);
        Self {
            directory,
            io,
            host,
            channels: Some(channels),
            registry,
            database,
            service,
        }
    }

    pub fn take_channels(&mut self) -> HostChannels {
        self.channels
            .take()
            .expect("one native owner for host channels")
    }

    pub async fn effects(&self) -> Vec<String> {
        let db = pool(&self.database).await;
        let rows =
            sqlx::query_scalar("SELECT id FROM effect_count ORDER BY rowid")
                .fetch_all(&db)
                .await
                .unwrap();
        db.close().await;
        rows
    }
}

impl Drop for InstalledChecklist {
    fn drop(&mut self) {
        self.host.detach();
    }
}

pub async fn seed_checklist(
    store: &Arc<Kv>,
    database: &Path,
    prefix: &str,
    second_row: &str,
    base: &str,
    identical: bool,
) {
    seed_rows(store, database, prefix, second_row, base, identical, false)
        .await;
}

async fn seed_rows(
    store: &Arc<Kv>,
    database: &Path,
    prefix: &str,
    second_row: &str,
    base: &str,
    identical: bool,
    row_editor: bool,
) {
    let mut tx = store.session().await;
    let mail = if identical { "Identical" } else { "Mail" };
    let invoice = if identical { "Identical" } else { "Invoice" };
    for (id, revision, title, note) in [
        (MAIL, "r-a", mail, "Buy a stamp"),
        (second_row, base, invoice, "File before Friday"),
    ] {
        let mut value =
            json!({"id":id,"revision":revision,"title":title,"done":false});
        if row_editor {
            value["note"] = json!(note);
        }
        tx.put(&format!("{prefix}{id}"), value);
    }
    tx.commit().await.unwrap();
    let counter = pool(database).await;
    sqlx::query("CREATE TABLE effect_count (id TEXT NOT NULL)")
        .execute(&counter)
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER count_mutations AFTER UPDATE OF value ON kv BEGIN INSERT INTO effect_count VALUES (new.key); END")
        .execute(&counter).await.unwrap();
    counter.close().await;
}

pub async fn pool(path: &Path) -> SqlitePool {
    SqlitePool::connect_with(SqliteConnectOptions::new().filename(path))
        .await
        .unwrap()
}
