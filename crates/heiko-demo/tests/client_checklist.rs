//! The opt-in checklist through Rune, the private desktop driver, and SQLite.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_agent::agent::Agent;
use heiko_luau_plugins::LuauPluginsUi;
use heiko_luau_plugins_host::{
    LuauPluginsHost,
    client_bundle,
    registry::{
        Registry,
        client_authority::{Grant, Operation, Policy},
    },
    runtime::{Files, PLUGIN, load},
    store::{Kv, Stores},
};
use heiko_testing::scripted::ScriptedModel;
use heiko_ui::{
    accounts::Credentials,
    host::{Admission, Host, HostChannels, HostConfig, LocalClient},
};
use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
    RecordId,
    binding::{Owner, Registry as Bindings},
    bundle::Verified,
    operation::{Frozen, Outcome, Status},
    read::{Page, RawPage, RawRecord, ReadState},
    resolve::{PublicPin, PublishedService, Resolution, Resolutions, resolve},
};
use heiko_ui_client_luau::{
    bundle::{Approval, PageInput, stage_list_page},
    list_page::Layout,
};
use heiko_ui_plugin::{
    ProjectCtx,
    Services,
    client_services::{Origin, port},
    registry::HostState,
};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    shell::{
        client_page::Mounted,
        root::{Catalog as Roots, Choice},
    },
};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    client_reads::{Request, Subscriptions},
    update::HostUpdate,
};
use serde_json::{Value, json};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

const PROVIDER: &str = "garden-records";
const LAYOUT: &str = "garden-layout";
const SERVICE: &str = "garden-records.tasks";
const PROJECT: &str = "garden";
const MAIL: &str = "mail";
const INVOICE: &str = "9007199254740993";
const INVOICE_BASE: &str = "revision-opaque-b";

const ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "root", render = function(_, nav, body)
    local function page(package)
        return nav.go({route = "plugin", address = {package = package, page = "tasks", params = {project = "garden"}}})
    end
    return ui.stack({
        ui.row({
            ui.button("Provider layout", page("garden-records"), "provider"),
            ui.button("Alternate layout", page("garden-layout"), "alternate"),
        }),
        body,
    })
end }
"#;

struct PageFixture {
    mounted: Arc<Mounted>,
    pin: PublicPin,
    origin: Origin,
}

struct World {
    runtime: tokio::runtime::Handle,
    host: Arc<Host>,
    channels: HostChannels,
    registry: Registry,
    store: Arc<Kv>,
    pages: [PageFixture; 2],
    prefix: String,
    database: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        self.host.detach();
    }
}

impl World {
    fn setup(path: &Path, prefix: &str, seed: bool, identical: bool) -> Self {
        Self::with_client_sources(path, prefix, seed, identical, false)
    }

    fn with_client_sources(
        path: &Path,
        prefix: &str,
        seed: bool,
        identical: bool,
        same_source: bool,
    ) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let io = runtime.handle().clone();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/client-checklist");
        let mut provider =
            Files::read(&fixture.join("provider"), PLUGIN).unwrap();
        provider.source = provider.source.replace("test-record/", prefix);
        let mut other = Files::read(&fixture.join("layout"), PLUGIN).unwrap();
        if same_source {
            let client = provider.manifest.client.as_mut().unwrap();
            client.imports.clear();
            let source = &provider.client.as_ref().unwrap().source;
            let alternate = other.client.as_mut().unwrap();
            assert!(!alternate.has_host);
            alternate.source.clone_from(source);
        }
        let (second_row, base) = if same_source {
            ("B", "r7")
        } else {
            (INVOICE, INVOICE_BASE)
        };
        let schema = provider.public_contract().unwrap().unwrap().schema;
        let export = PublishedService {
            provider: PackageId::new(PROVIDER),
            name: SERVICE.to_owned(),
            schema: schema.0["tasks"].clone(),
        };
        let pages = [
            presentation(&provider, &export, 1),
            presentation(&other, &export, 1),
        ];
        let store_path = path.join("stores");
        let database = store_path.join(PROVIDER).join("garden.db");
        let (registry, store, services, runs) = runtime.block_on(async {
            let loaded = load(PROVIDER, provider).await.unwrap();
            let registry = Registry::at(
                path.join("packages"),
                path.join("allow.json"),
                || {},
            )
            .with_stores(Arc::new(Stores::at(store_path)))
            .with_built_in(vec![loaded]);
            registry.load_built_in().await;
            registry.lists_projects(&[ProjectCtx {
                id: PROJECT.into(),
                name: PROJECT.to_owned(),
                repos: Vec::new(),
            }]);
            registry.set_client_service_policy(policy());
            let store = registry.stores().of(PROVIDER, PROJECT).await.unwrap();
            if seed {
                seed_checklist(
                    &store, &database, prefix, second_row, base, identical,
                )
                .await;
            }
            let hosted: HostState = Box::new(registry.clone());
            let ui = heiko_ui_plugin::Registry::new()
                .with(LuauPluginsUi)
                .host(LuauPluginsHost);
            let services = ui
                .get("heiko-luau-plugins")
                .unwrap()
                .provide(&hosted, Services::default());
            let runs = heiko_store_sqlite::memory().await.unwrap();
            (registry, store, services, runs)
        });
        let config = HostConfig {
            credentials: Credentials::new(path.join("config")),
            model: Some("test-model".to_owned()),
            store: path.join("run.db"),
            repos: path.join("repos"),
            settings: path.join("model.json"),
            project_list: path.join("projects.json"),
            home: Some(path.join("home")),
            services: Services::default(),
        };
        let (host, events) = Host::with_agent_no_jobs(
            runtime,
            Agent::new(ScriptedModel::new()),
            runs,
            config,
        );
        let (host, channels) = host
            .with_service(port(&services).unwrap().clone())
            .drive(events);
        Self {
            runtime: io,
            host,
            channels,
            registry,
            store,
            pages,
            prefix: prefix.to_owned(),
            database,
        }
    }

    fn client(&self, index: usize) -> LocalClient {
        self.channels
            .events_tx
            .client(self.pages[index].origin.clone())
    }

    fn refresh(&self, index: usize) -> Page {
        let mounted = &self.pages[index];
        let mount = mounted.mounted.mount();
        let mut reads = Subscriptions::default();
        let selected = reads.select(mount, [mounted.mounted.query().clone()]);
        let [Request::Fetch(ticket)] = selected.requests.as_slice() else {
            panic!("one selected query")
        };
        let answers = self
            .runtime
            .block_on(
                self.client(index).read(ticket.clone(), mounted.pin.clone()),
            )
            .deliver(&mut reads);
        let ReadState::Ready(page) = &*answers[0].state else {
            panic!("ready private read: {:?}", answers[0].state)
        };
        mounted
            .mounted
            .publish(&ReadState::Ready(page.clone()))
            .unwrap();
        page.clone()
    }

    fn window(&self, width: f32) -> RuneScreenRunner {
        let mut state = RuneShellState::new_workspace(width);
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(Catalog {
                projects: vec![Project::new(PROJECT, PROJECT, [])],
                ..Default::default()
            })),
            0,
        );
        state.select_workspace_project(&PROJECT.into());
        state.take_workspace_events();
        for page in &self.pages {
            state.mount_client_page(Arc::clone(&page.mounted)).unwrap();
        }
        let id = ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new("test-root"),
            contribution: ContributionId::new("root"),
        };
        let mut roots = Roots::default();
        roots
            .register_luau(
                id.clone(),
                1,
                [("client".to_owned(), ROOT.to_owned())].into(),
                "client".to_owned(),
            )
            .unwrap();
        RuneScreenRunner::with_root(
            state,
            (width, 840.0),
            &roots,
            &Choice::Installed(id),
        )
        .unwrap()
    }

    fn submit(
        &self,
        index: usize,
        operation: Frozen,
        admission: Admission,
    ) -> Outcome {
        let request = operation.request().clone();
        self.runtime.block_on(async {
            let submitted = self.client(index).submit(operation);
            assert_eq!(submitted.admitted.await.unwrap(), Ok(admission));
            let answer = submitted.answer.await.unwrap();
            assert_eq!(answer.id, request.id);
            assert_eq!(answer.project, PROJECT);
            assert_eq!(answer.origin, self.pages[index].origin);
            self.pages[index].mounted.finish(answer.id);
            answer.result.unwrap()
        })
    }

    fn row(&self, id: &str) -> Value {
        self.runtime.block_on(async {
            self.store
                .session()
                .await
                .get(&format!("{}{id}", self.prefix))
                .await
                .unwrap()
                .unwrap()
        })
    }

    fn effects(&self) -> Vec<String> {
        self.runtime.block_on(async {
            let pool = pool(&self.database).await;
            let writes = sqlx::query_scalar(
                "SELECT id FROM effect_count ORDER BY rowid",
            )
            .fetch_all(&pool)
            .await
            .unwrap();
            pool.close().await;
            writes
        })
    }
}

async fn seed_checklist(
    store: &Arc<Kv>,
    database: &Path,
    prefix: &str,
    second_row: &str,
    base: &str,
    identical: bool,
) {
    let mut tx = store.session().await;
    let mail = if identical { "Identical" } else { "Mail" };
    let invoice = if identical { "Identical" } else { "Invoice" };
    tx.put(
        &format!("{prefix}{MAIL}"),
        json!({"id":MAIL,"revision":"r-a","title":mail,"done":false}),
    );
    tx.put(
        &format!("{prefix}{second_row}"),
        json!({"id":second_row,"revision":base,"title":invoice,"done":false}),
    );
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

async fn pool(path: &Path) -> SqlitePool {
    SqlitePool::connect_with(SqliteConnectOptions::new().filename(path))
        .await
        .unwrap()
}

fn policy() -> Policy {
    Policy {
        host: "desk".to_owned(),
        projects: [("owner".to_owned(), [PROJECT.to_owned()].into())].into(),
        approved_clients: [PROVIDER, LAYOUT]
            .map(|name| ("owner".to_owned(), PackageId::new(name)))
            .into(),
        selected_providers: [(SERVICE.to_owned(), PackageId::new(PROVIDER))]
            .into(),
        grants: [PROVIDER, LAYOUT]
            .into_iter()
            .flat_map(|caller| {
                [
                    Operation::Query("list".to_owned()),
                    Operation::Command("finish".to_owned()),
                ]
                .map(|operation| Grant {
                    principal: "owner".to_owned(),
                    caller: PackageId::new(caller),
                    project: PROJECT.to_owned(),
                    provider: PackageId::new(PROVIDER),
                    service: SERVICE.to_owned(),
                    operation,
                })
            })
            .collect::<BTreeSet<_>>(),
    }
}

fn presentation(
    files: &Files,
    provider: &PublishedService,
    window: u64,
) -> PageFixture {
    let (package, exports) = client_bundle::public_exports(files).unwrap();
    let client = files.manifest.client.as_ref().unwrap();
    let resolved = resolve(
        &package,
        &exports,
        std::slice::from_ref(provider),
        &BTreeMap::new(),
        client.imports.clone(),
        &Resolutions::new(),
    )
    .unwrap();
    let Resolution::Available(service) = &resolved["tasks"] else {
        panic!("pinned checklist")
    };
    let pin = service.public.clone();
    let bundle = client_bundle::pack(files, &resolved, &[], &[]).unwrap();
    assert_eq!(bundle.files, ["src/client.luau"]);
    let verified = Verified::verify(&bundle.bytes, &bundle.digest).unwrap();
    let approved = BTreeMap::from([("tasks".into(), pin.clone())]);
    let owner = Owner {
        window,
        surface: "checklist".into(),
        package: package.clone(),
        contribution: ContributionId::new("tasks"),
        project: Some(PROJECT.into()),
    };
    let mount = Bindings::<()>::default().mount(owner.clone()).unwrap();
    let (source, _) = stage_list_page(
        &verified,
        &Approval {
            package: &package,
            digest: &bundle.digest,
            pins: &approved,
        },
        PageInput {
            mount,
            owner: &owner,
            host: "desk",
            principal: "owner",
            project: PROJECT,
            read: &ReadState::Loading,
            layout: Layout::Stack,
        },
    )
    .unwrap();
    let origin = Origin {
        host: "desk".to_owned(),
        principal: "owner".to_owned(),
        package,
    };
    let mounted =
        Mounted::new(source, origin.clone(), PROJECT.to_owned(), window)
            .unwrap();
    PageFixture {
        mounted,
        pin,
        origin,
    }
}

fn click_label(runner: &mut RuneScreenRunner, label: &str) {
    let control = runner
        .elements()
        .into_iter()
        .find(|element| {
            !element.exiting
                && element.role == "button"
                && element.label.as_deref() == Some(label)
        })
        .expect("visible Luau navigation");
    runner.click(control.key.as_deref().unwrap()).unwrap();
}

fn press(
    world: &World,
    runner: &mut RuneScreenRunner,
    index: usize,
    record: &str,
) -> Frozen {
    let key = world.pages[index]
        .mounted
        .control(&RecordId::new(record), "finish")
        .expect("live native binding");
    runner.click(&key).unwrap();
    let [submission] = runner
        .state_mut()
        .take_client_submissions()
        .try_into()
        .ok()
        .expect("one clicked command");
    assert_eq!(submission.origin, world.pages[index].origin);
    assert_eq!(submission.operation.request().target.id.as_str(), record);
    assert_eq!(submission.operation.request().project, PROJECT);
    assert_eq!(
        submission.operation.request().pin.provider.as_str(),
        PROVIDER
    );
    assert_eq!(submission.operation.request().pin.name, SERVICE);
    submission.operation
}

fn shows(runner: &RuneScreenRunner, label: &str) -> bool {
    runner.elements().into_iter().any(|element| {
        !element.exiting && element.text.as_deref() == Some(label)
    })
}

#[test]
fn client_export_execution_runs_the_same_verified_page_against_the_real_provider()
 {
    let mut requests = Vec::new();
    for (index, prefix, width) in
        [(0, "test-record/", 1440.0), (1, "private-alt/", 390.0)]
    {
        let directory = tempfile::tempdir().unwrap();
        let world = World::with_client_sources(
            directory.path(),
            prefix,
            true,
            false,
            true,
        );
        world.refresh(index);
        let mut runner = world.window(width);
        click_label(
            &mut runner,
            ["Provider layout", "Alternate layout"][index],
        );
        assert!(shows(&runner, "Checklist"));
        let frozen = press(&world, &mut runner, index, "B");
        let request = frozen.request();
        assert_eq!(request.pin.version.get(), 1);
        assert_eq!(request.target.revision.as_str(), "r7");
        assert_eq!(request.method, "finish");
        assert!(request.arguments.is_empty());
        let applied = world.submit(index, frozen.clone(), Admission::Accepted);
        let Outcome::Applied { resource } = &applied else {
            panic!("verified control refused: {applied:?}");
        };
        assert_eq!(resource.record.id.as_str(), "B");
        assert_eq!(world.effects(), [format!("{prefix}B")]);
        assert_eq!(world.row("B")["done"], true);
        assert_eq!(world.row(MAIL)["done"], false);
        requests.push(request.clone());
    }
    requests[1].id = requests[0].id;
    assert_eq!(requests[0], requests[1]);
}

#[test]
fn client_local_checklist_writes_one_row_and_reopens_in_both_layouts() {
    for (prefix, index) in [("test-record/", 0), ("private-alt/", 1)] {
        for width in [390.0, 1440.0] {
            let directory = tempfile::tempdir().unwrap();
            let world = World::setup(directory.path(), prefix, true, false);
            world.refresh(0);
            world.refresh(1);
            let mut runner = world.window(width);
            let titles = ["Provider layout", "Alternate layout"];
            for (i, title) in titles.into_iter().enumerate() {
                click_label(&mut runner, title);
                assert!(shows(
                    &runner,
                    ["Checklist", "Alternate checklist"][i]
                ));
            }
            click_label(&mut runner, titles[index]);
            let frozen = press(&world, &mut runner, index, INVOICE);
            assert_eq!(frozen.request().target.revision.as_str(), INVOICE_BASE);
            let id = frozen.request().id;
            let result =
                world.submit(index, frozen.clone(), Admission::Accepted);
            let Outcome::Applied { resource } = &result else {
                panic!("checklist result {result:?}")
            };
            assert_eq!(resource.record.id.as_str(), INVOICE);
            assert_eq!(world.effects(), [format!("{prefix}{INVOICE}")]);
            assert_eq!(world.row(MAIL)["done"], false);
            assert_eq!(world.row(MAIL)["revision"], "r-a");
            drop(world);

            let reopened = World::setup(directory.path(), prefix, false, false);
            assert_eq!(
                reopened.row(INVOICE)["revision"],
                resource.record.revision.as_str()
            );
            assert_eq!(reopened.row(INVOICE)["done"], true);
            let status = reopened.runtime.block_on(
                reopened.client(index).status(PROJECT.to_owned(), id),
            );
            assert_eq!(
                status.result,
                Ok(Status::Terminal {
                    version: 1,
                    outcome: result.clone()
                })
            );
            assert_eq!(
                reopened.submit(index, frozen, Admission::Accepted),
                result
            );
            assert_eq!(reopened.effects(), [format!("{prefix}{INVOICE}")]);

            reopened.refresh(0);
            reopened.refresh(1);
            let mut fresh = reopened.window(width);
            for (i, title) in titles.into_iter().enumerate() {
                click_label(&mut fresh, title);
                assert!(shows(
                    &fresh,
                    ["Completed Invoice", "Done Invoice"][i]
                ));
                assert!(
                    reopened.pages[i]
                        .mounted
                        .control(&RecordId::new(MAIL), "finish")
                        .is_some()
                );
                assert!(
                    reopened.pages[i]
                        .mounted
                        .control(&RecordId::new(INVOICE), "finish")
                        .is_none()
                );
            }
        }
    }
}

#[test]
fn client_local_checklist_keeps_record_identity_under_reorder_conflict_and_denial()
 {
    let directory = tempfile::tempdir().unwrap();
    let world = World::setup(directory.path(), "test-record/", true, true);
    let page = world.refresh(0);
    let mounted = &world.pages[0].mounted;
    let mut runner = world.window(390.0);
    click_label(&mut runner, "Provider layout");
    let key = mounted.control(&RecordId::new(INVOICE), "finish").unwrap();
    let position = |runner: &RuneScreenRunner| {
        runner
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting && element.key.as_deref() == Some(&key)
            })
            .unwrap()
            .rect[1]
    };
    let before = position(&runner);
    let pin = &world.pages[0].pin;
    let reversed = Page::validate(
        page.key().clone(),
        RawPage {
            snapshot: page.snapshot().clone(),
            rows: page
                .rows()
                .iter()
                .rev()
                .map(|row| RawRecord {
                    id: row.reference.id.clone(),
                    revision: row.reference.revision.clone(),
                    fields: row
                        .fields
                        .iter()
                        .map(|(name, value)| {
                            (name.clone(), serde_json::to_value(value).unwrap())
                        })
                        .collect(),
                })
                .collect(),
            next: None,
        },
        &pin.queries["list"],
        &pin.row,
    )
    .unwrap();
    mounted.publish(&ReadState::Ready(reversed)).unwrap();
    runner.invalidate();
    runner.settle();
    assert_ne!(position(&runner), before);
    assert_eq!(
        mounted.control(&RecordId::new(INVOICE), "finish"),
        Some(key)
    );

    let mut newer = world.row(INVOICE);
    newer["revision"] = json!("changed-by-other-device");
    world.runtime.block_on(async {
        let mut tx = world.store.session().await;
        tx.put("test-record/9007199254740993", newer.clone());
        tx.commit().await.unwrap();
    });
    let before = world.effects();
    let stale = press(&world, &mut runner, 0, INVOICE);
    assert_eq!(stale.request().target.revision.as_str(), INVOICE_BASE);
    assert!(matches!(world.submit(0, stale, Admission::Accepted),
        Outcome::Conflict { current: Some(resource) } if resource.record.revision.as_str() == "changed-by-other-device"));
    assert_eq!(world.effects(), before);
    assert_eq!(world.row(INVOICE), newer);

    world
        .runtime
        .block_on(world.registry.set_enabled(PROVIDER, false))
        .unwrap();
    let denied = press(&world, &mut runner, 0, MAIL);
    assert_eq!(world.submit(0, denied, Admission::Refused), Outcome::Denied);
    assert_eq!(world.effects(), before);
    assert_eq!(world.row(MAIL)["done"], false);
}

#[test]
fn client_service_installed_window_executes_exact_invoice_with_default_policy()
{
    use heiko_luau_plugins::Standing;
    use heiko_luau_plugins_host::{
        client_fixture::PIN_FILE,
        client_pins::SchemaPins,
        packages,
    };
    use heiko_ui_client::read::ReadState;
    use heiko_ui_plugin::{
        client_services::{Error, INSTALLED_PRINCIPAL},
        vcs::Open,
    };
    use heiko_vcs::{Identity, JjVcs};

    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let data = root.join("data");
    let provider = root.join("provider");
    let layout = root.join("layout");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/client-checklist");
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
        let found = packages::install(&provider, &data, &vcs).await.unwrap();
        let installed = packages::install(&layout, &data, &vcs).await.unwrap();
        assert_eq!(installed.repository, found.repository);
        let repo = heiko_ui_plugin::vcs::Vcs::open(
            &vcs,
            &found.repository,
            Open::Existing,
        )
        .await
        .unwrap();
        let registry =
            Registry::at(found.repository, data.join("allowed.json"), || {})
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
                panic!("expected to review {package}: {:?}", review.standing);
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
        seed_checklist(
            &store,
            &database,
            "test-record/",
            INVOICE,
            INVOICE_BASE,
            false,
        )
        .await;
        (registry, heiko_store_sqlite::memory().await.unwrap())
    });
    let config = HostConfig {
        credentials: Credentials::new(root.join("config")),
        model: Some("test-model".to_owned()),
        store: root.join("run.db"),
        repos: root.join("repos"),
        settings: root.join("model.json"),
        project_list: root.join("projects.json"),
        home: Some(root.join("home")),
        services: Services::default(),
    };
    let (host, events) = Host::with_agent_no_jobs(
        runtime,
        Agent::new(ScriptedModel::new()),
        runs,
        config,
    );
    let service = registry.client_service_port();
    let (host, channels) = host.with_service(service.clone()).drive(events);
    let host_id = host.replica_id().to_string();
    let mut state = RuneShellState::new_workspace(1280.0);
    state.apply_host_update(
        &HostUpdate::catalog(Catalog {
            projects: vec![Project::new(PROJECT, PROJECT, [])],
            ..Default::default()
        }),
        0,
    );
    state.select_workspace_project(&PROJECT.into());
    state
        .configure_desktop_layouts(root, host_id.clone())
        .unwrap();
    assert!(
        state.update_installed_presentations(
            host.installed_client_presentations()
        )
    );
    let mut runner = RuneScreenRunner::new(state, (1280.0, 840.0));
    runner.click("nav-client-page-garden-layout/tasks").unwrap();
    let (mount, origin, call) =
        runner.state().active_installed_client_read().unwrap();
    assert_eq!(origin.host, host_id);
    assert_eq!(origin.principal, INSTALLED_PRINCIPAL);
    assert_eq!(origin.package.as_str(), LAYOUT);
    let read = io.block_on(host.read_installed_client(origin.clone(), call));
    assert!(matches!(read, ReadState::Ready(_)));
    assert!(runner.state().apply_installed_client_read(mount, &read));
    runner.invalidate();
    runner.settle();
    assert!(shows(&runner, "Invoice"));
    click_label(&mut runner, "Finish Invoice");
    let [submission] = runner
        .state_mut()
        .take_client_submissions()
        .try_into()
        .ok()
        .expect("one clicked operation");
    let operation: Frozen = submission.operation;
    let request = operation.request();
    assert_eq!(submission.origin, origin);
    assert_eq!(request.project, PROJECT);
    assert_eq!(request.target.id.as_str(), INVOICE);
    assert_eq!(request.target.revision.as_str(), INVOICE_BASE);

    io.block_on(async {
        let counter = pool(&database).await;
        let effects = || {
            sqlx::query_scalar::<_, String>(
                "SELECT id FROM effect_count ORDER BY rowid",
            )
            .fetch_all(&counter)
        };
        assert!(matches!(
            service.submit(origin.clone(), operation.clone()).await,
            Err(Error::Denied)
        ));
        let mut other_host = origin.clone();
        other_host.host = "another-host".to_owned();
        let wrong = channels
            .events_tx
            .installed_client(other_host)
            .submit(operation.clone());
        assert_eq!(wrong.admitted.await.unwrap(), Ok(Admission::Refused));
        assert_eq!(wrong.answer.await.unwrap().result, Ok(Outcome::Denied));
        assert!(effects().await.unwrap().is_empty());
        let client = channels.events_tx.installed_client(origin.clone());
        let mut expected = None;
        for _ in 0..2 {
            let submission = client.submit(operation.clone());
            assert_eq!(
                submission.admitted.await.unwrap(),
                Ok(Admission::Accepted)
            );
            let answer = submission.answer.await.unwrap();
            assert_eq!(answer.origin, origin);
            assert_eq!(answer.project, PROJECT);
            assert_eq!(answer.id, request.id);
            let answer = answer.result.unwrap();
            assert!(matches!(answer, Outcome::Applied { .. }));
            assert_eq!(*expected.get_or_insert_with(|| answer.clone()), answer);
            assert_eq!(
                effects().await.unwrap(),
                [format!("test-record/{INVOICE}")]
            );
        }
        assert_eq!(
            service.status(origin, PROJECT.to_owned(), request.id).await,
            Ok(Status::NeedsReview)
        );
        registry.set_enabled(PROVIDER, false).await.unwrap();
        let expected = Ok(Status::Terminal {
            version: 1,
            outcome: expected.unwrap(),
        });
        assert_eq!(
            client.status(PROJECT.to_owned(), request.id).await.result,
            expected
        );
        assert_eq!(
            client
                .status("elsewhere".to_owned(), request.id)
                .await
                .result,
            Ok(Status::NeedsReview)
        );
        registry.lists_projects(&[]);
        assert_eq!(
            client.status(PROJECT.to_owned(), request.id).await.result,
            Ok(Status::NeedsReview)
        );
        let rejected = client.submit(operation.clone());
        assert_eq!(rejected.admitted.await.unwrap(), Ok(Admission::Refused));
        assert_eq!(rejected.answer.await.unwrap().result, Ok(Outcome::Denied));
        assert_eq!(
            effects().await.unwrap(),
            [format!("test-record/{INVOICE}")]
        );
        counter.close().await;
    });
    host.detach();
}
