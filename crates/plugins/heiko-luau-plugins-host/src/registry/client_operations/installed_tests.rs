use std::{collections::BTreeMap, path::Path, sync::Arc};

use hegel::{TestCase, generators as gs};
use heiko_testing::block_on_io;
use heiko_ui_client::{
    PackageId,
    RecordId,
    RecordRef,
    Revision,
    activation::Proposal,
    imports::ServiceImport,
    operation::{Frozen, OperationId, Outcome, Status, SubmittedFields},
    read::QueryScope,
    resolve::{PublicPin, PublishedService, Resolution, Resolutions, resolve},
};
use heiko_ui_plugin::{
    ProjectCtx,
    client_services::{Error, INSTALLED_PRINCIPAL},
};
use serde_json::json;
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};

use super::{Access, Caller, Registry, tests::seed};
use crate::{
    registry::{
        Active,
        client_authority::{Policy, tests::registry},
        client_installed::{self, Presentation},
    },
    runtime::{Files, Loaded, PLUGIN, load},
    store::Stores,
};

const PROJECT: &str = "work";
const HOST: &str = "desk";
const SERVICE: &str = "first.tasks";

struct Fixture {
    host: Registry,
    provider: Loaded,
    replacement: Loaded,
    alternate: Loaded,
    layout: [Presentation; 2],
    origins: [Caller; 2],
    pin: PublicPin,
}

async fn fixture(path: &Path) -> Fixture {
    let (host, provider, alternate) = registry().await;
    let host = host.with_stores(Arc::new(Stores::at(path.to_owned())));
    host.set_client_service_policy(Policy::default());
    let mut replacement = provider.files.clone();
    replacement
        .source
        .push_str("\n-- Replacement code with the same ABI\n");
    let replacement = load("first", replacement).await.unwrap();
    assert_ne!(replacement.digest, provider.digest);
    let layout = ["layout", "other-layout"].map(|name| {
        let manifest = format!(r#"name = "{name}"
version = "1.0.0"
description = "fixture"
[client]
api = 1
[client.imports.tasks]
service = "{SERVICE}"
version = 1
queries = ["list"]
commands = ["finish"]
"#);
        let paths = [
            ("heiko.toml".to_owned(), manifest.into_bytes()),
            ("src/client.luau".to_owned(), b"local ui = require('heiko').ui; return ui.root { id = 'window', render = function(_, _, base) return base end }".to_vec()),
        ];
        let files = Files::from_paths(&paths, PLUGIN).unwrap();
        client_installed::prepare(files, &paths, &[published(&provider)], &BTreeMap::new()).unwrap()
    });
    let pin = layout[0].pins["tasks"].clone();
    assert_eq!(layout[1].pins["tasks"], pin);
    let origins = ["layout", "other-layout"].map(|package| Caller {
        host: HOST.to_owned(),
        principal: INSTALLED_PRINCIPAL.to_owned(),
        package: PackageId::new(package),
    });
    Fixture {
        host,
        provider,
        replacement,
        alternate,
        layout,
        origins,
        pin,
    }
}

fn published(provider: &Loaded) -> PublishedService {
    PublishedService {
        provider: PackageId::new(provider.declaration.name.clone()),
        name: SERVICE.to_owned(),
        schema: provider.services["tasks"].schema.clone(),
    }
}

fn pin_for(provider: &Loaded, method: &str) -> PublicPin {
    let export = published(provider);
    let import = ServiceImport {
        service: export.name.clone(),
        version: export.schema.version,
        queries: ["list".to_owned()].into(),
        commands: [method.to_owned()].into(),
        optional: false,
    };
    let pins = resolve(
        &PackageId::new("layout"),
        &[],
        &[export],
        &BTreeMap::new(),
        [("tasks".to_owned(), import)],
        &Resolutions::new(),
    )
    .unwrap();
    let Resolution::Available(pin) = &pins["tasks"] else {
        panic!("missing test pin")
    };
    pin.public.clone()
}

fn operation(pin: &PublicPin, method: &str, target: &str) -> Frozen {
    operation_with_id(OperationId::new(), pin, method, target)
}

fn operation_with_id(
    id: OperationId,
    pin: &PublicPin,
    method: &str,
    target: &str,
) -> Frozen {
    let proposal = Proposal {
        scope: QueryScope {
            host: HOST.to_owned(),
            principal: INSTALLED_PRINCIPAL.to_owned(),
            provider: pin.provider.clone(),
            service: pin.name.clone(),
            project: PROJECT.to_owned(),
            version: pin.version,
            query: "list".to_owned(),
            arguments: BTreeMap::new(),
        },
        pin: pin.clone(),
        command: method.to_owned(),
        record: RecordRef {
            id: RecordId::new(target),
            revision: Revision::new("base"),
        },
        arguments: BTreeMap::new(),
    };
    Frozen::submit(id, &proposal, &SubmittedFields::new()).unwrap()
}

impl Fixture {
    fn apply_approval(&self, index: usize, on: bool) {
        let mut state = self.host.0.state.write().unwrap();
        let name = self.origins[index].package.as_str().to_owned();
        if on {
            state.presentations.insert(name, self.layout[index].clone());
        } else {
            state.presentations.remove(&name);
        }
    }

    fn select_alternate(&self, selected: bool) {
        let mut policy = Policy::default();
        if selected {
            policy
                .selected_providers
                .insert(SERVICE.to_owned(), PackageId::new("second"));
        }
        self.host.set_client_service_policy(policy);
    }

    fn replace_provider(&self) {
        let mut state = self.host.0.state.write().unwrap();
        state
            .active
            .retain(|provider| provider.loaded.declaration.name != "first");
        state.active.push(Active {
            loaded: self.replacement.clone(),
            settings: self.replacement.declaration.default_settings(),
        });
    }

    fn list_project(&self, on: bool) {
        let projects = [ProjectCtx {
            id: PROJECT.into(),
            name: PROJECT.to_owned(),
            repos: vec![],
        }];
        self.host.lists_projects(if on { &projects } else { &[] });
    }

    async fn reserve(&self, index: usize, op: &Frozen) -> Outcome {
        self.host
            .reserve_records_with(Access::Installed, &self.origins[index], op)
            .await
            .unwrap()
    }

    async fn status(&self, index: usize, id: OperationId) -> Status {
        self.host
            .records_status_for(
                Access::Installed,
                &self.origins[index],
                PROJECT,
                id,
            )
            .await
            .unwrap()
    }
}

async fn counter(dir: &Path) -> SqlitePool {
    let db = SqlitePool::connect_with(
        SqliteConnectOptions::new().filename(dir.join("first/work.db")),
    )
    .await
    .unwrap();
    sqlx::query("CREATE TABLE effects (key TEXT NOT NULL)")
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("CREATE TRIGGER effect AFTER UPDATE OF value ON kv BEGIN INSERT INTO effects VALUES (new.key); END").execute(&db).await.unwrap();
    db
}

#[tokio::test]
async fn client_service_installed_refusals_leave_no_receipt_or_effect() {
    for condition in [
        "project removed",
        "explicit project restriction",
        "unimported",
        "different provider pin",
        "disabled provider",
        "disabled layout",
        "revoked layout",
        "remote spelling",
        "same-name replacement after admission",
        "layout revoked after admission",
    ] {
        let root = tempfile::tempdir().unwrap();
        let world = fixture(root.path()).await;
        seed(&world.host).await;
        let db = counter(root.path()).await;
        world.apply_approval(0, true);
        let mut command = operation(&world.pin, "finish", "a");
        let admitted = condition.ends_with("after admission");
        if admitted {
            assert_eq!(world.reserve(0, &command).await, Outcome::Accepted);
        }
        let outcome = match condition {
            "project removed" => {
                world.list_project(false);
                Outcome::Denied
            }
            "explicit project restriction" => {
                let mut policy = Policy::default();
                policy.projects.insert(
                    INSTALLED_PRINCIPAL.to_owned(),
                    ["home".to_owned()].into(),
                );
                world.host.set_client_service_policy(policy);
                Outcome::Denied
            }
            "unimported" => {
                command = operation(
                    &pin_for(&world.provider, "reopen"),
                    "reopen",
                    "a",
                );
                Outcome::Unsupported
            }
            "different provider pin" => {
                command = operation(
                    &pin_for(&world.alternate, "finish"),
                    "finish",
                    "a",
                );
                Outcome::Unsupported
            }
            "disabled provider" => {
                world
                    .host
                    .0
                    .state
                    .write()
                    .unwrap()
                    .disabled
                    .insert("first".to_owned());
                Outcome::Denied
            }
            "disabled layout" => {
                world
                    .host
                    .0
                    .state
                    .write()
                    .unwrap()
                    .disabled
                    .insert("layout".to_owned());
                Outcome::Denied
            }
            "revoked layout" | "layout revoked after admission" => {
                world.apply_approval(0, false);
                Outcome::Denied
            }
            "same-name replacement after admission" => {
                world.replace_provider();
                Outcome::Unsupported
            }
            "remote spelling" => Outcome::Denied,
            _ => unreachable!(),
        };
        let id = command.request().id;
        if admitted {
            let result = world
                .host
                .execute_records_with(Access::Installed, &world.origins[0], id)
                .await
                .unwrap();
            assert_eq!(result, Some(outcome), "{condition}");
        } else {
            if condition == "remote spelling" {
                let port = world.host.client_service_port();
                assert!(matches!(
                    port.submit(world.origins[0].clone(), command).await,
                    Err(Error::Denied)
                ));
            } else {
                assert_eq!(
                    world.reserve(0, &command).await,
                    outcome,
                    "{condition}"
                );
            }
            assert!(
                world
                    .host
                    .stores()
                    .client_operations()
                    .await
                    .unwrap()
                    .client_receipt(&world.origins[0], id)
                    .await
                    .unwrap()
                    .is_none(),
                "{condition}"
            );
        }
        let effects: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM effects")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(effects, 0, "{condition}");
        db.close().await;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModelReceipt {
    Pending,
    Applied,
    Denied,
    Unsupported,
}

fn model_outcome(outcome: &Outcome) -> ModelReceipt {
    match outcome {
        Outcome::Applied { .. } => ModelReceipt::Applied,
        Outcome::Denied => ModelReceipt::Denied,
        Outcome::Unsupported => ModelReceipt::Unsupported,
        other => panic!("unexpected command outcome: {other:?}"),
    }
}

#[hegel::test(test_cases = 24)]
fn client_service_installed_approval_and_restart_match_a_scoped_receipt_model(
    tc: TestCase,
) {
    let actions = tc.draw(
        gs::vecs(gs::tuples!(
            gs::integers::<u8>().max_value(7),
            gs::booleans(),
            gs::booleans()
        ))
        .max_size(28),
    );
    block_on_io(async move {
        let root = tempfile::tempdir().unwrap();
        let mut world = fixture(root.path()).await;
        let keys = [["a", "b"], ["c", "d"]];
        let ids = [OperationId::new(), OperationId::new()];
        let operations = keys.map(|keys| {
            std::array::from_fn::<_, 2, _>(|slot| {
                operation_with_id(ids[slot], &world.pin, "finish", keys[slot])
            })
        });
        let store = world.host.stores().of("first", PROJECT).await.unwrap();
        let mut tx = store.session().await;
        for key in keys.into_iter().flatten() {
            tx.put(
                &format!("task/{key}"),
                json!({"id": key, "revision": "base", "done": false}),
            );
        }
        tx.commit().await.unwrap();
        let db = counter(root.path()).await;
        let mut approved = [true, true];
        let mut alternate = false;
        world.apply_approval(0, true);
        world.apply_approval(1, true);
        let mut receipts = BTreeMap::new();
        let admit = |approved: bool, alternate: bool| {
            if !approved {
                Outcome::Denied
            } else if alternate {
                Outcome::Unsupported
            } else {
                Outcome::Accepted
            }
        };
        let finish = |approved: bool, alternate: bool| match admit(
            approved, alternate,
        ) {
            Outcome::Denied => ModelReceipt::Denied,
            Outcome::Unsupported => ModelReceipt::Unsupported,
            Outcome::Accepted => ModelReceipt::Applied,
            _ => unreachable!(),
        };
        let schedule = [(3, false, false), (3, true, false), (7, false, false)]
            .into_iter()
            .chain(actions);
        for (event, who, which) in schedule {
            let who = usize::from(who);
            let which = usize::from(which);
            let id = ids[which];
            let key = (world.origins[who].package.as_str().to_owned(), id);
            match event {
                0 | 1 => {
                    approved[who] = event == 0;
                    world.apply_approval(who, approved[who]);
                }
                2 => {
                    alternate = which == 1;
                    world.select_alternate(alternate);
                }
                3 | 4 => {
                    let expected = admit(approved[who], alternate);
                    assert_eq!(
                        world.reserve(who, &operations[who][which]).await,
                        expected
                    );
                    if expected == Outcome::Accepted {
                        receipts.entry(key).or_insert(ModelReceipt::Pending);
                    }
                }
                5 => {
                    let result = world
                        .host
                        .execute_records_with(
                            Access::Installed,
                            &world.origins[who],
                            id,
                        )
                        .await
                        .unwrap();
                    let expected = receipts.get_mut(&key).map(|receipt| {
                        if *receipt == ModelReceipt::Pending {
                            *receipt = finish(approved[who], alternate);
                        }
                        *receipt
                    });
                    assert_eq!(result.as_ref().map(model_outcome), expected);
                }
                6 => {
                    assert_eq!(
                        world
                            .host
                            .records_status_for(
                                Access::Installed,
                                &world.origins[who],
                                "elsewhere",
                                id
                            )
                            .await
                            .unwrap(),
                        Status::NeedsReview
                    );
                }
                7 => {
                    drop(world);
                    world = fixture(root.path()).await;
                    world.select_alternate(alternate);
                    for (i, approved) in approved.into_iter().enumerate() {
                        world.apply_approval(i, approved);
                        for id in ids {
                            if let Some(ModelReceipt::Pending) =
                                receipts.get(&(
                                    world.origins[i]
                                        .package
                                        .as_str()
                                        .to_owned(),
                                    id,
                                ))
                            {
                                receipts.insert(
                                    (
                                        world.origins[i]
                                            .package
                                            .as_str()
                                            .to_owned(),
                                        id,
                                    ),
                                    finish(approved, alternate),
                                );
                            }
                        }
                    }
                    world
                        .host
                        .client_service_port()
                        .recover_installed(HOST.to_owned())
                        .await
                        .unwrap();
                }
                _ => unreachable!(),
            }
            for (i, is_approved) in approved.into_iter().enumerate() {
                for id in ids {
                    let expected = is_approved
                        .then(|| {
                            receipts
                                .get(&(
                                    world.origins[i]
                                        .package
                                        .as_str()
                                        .to_owned(),
                                    id,
                                ))
                                .copied()
                        })
                        .flatten();
                    let got = world.status(i, id).await;
                    let observed = match got {
                        Status::NeedsReview => None,
                        Status::Pending => Some(ModelReceipt::Pending),
                        Status::Terminal {
                            version: 1,
                            outcome,
                        } => Some(model_outcome(&outcome)),
                        other => panic!("unexpected status: {other:?}"),
                    };
                    assert_eq!(observed, expected);
                }
            }
            let effects: Vec<String> =
                sqlx::query_scalar("SELECT key FROM effects ORDER BY key")
                    .fetch_all(&db)
                    .await
                    .unwrap();
            let expected: Vec<String> = world
                .origins
                .iter()
                .zip(keys)
                .flat_map(|(origin, keys)| {
                    ids.into_iter()
                        .zip(keys)
                        .filter_map(|(id, key)| {
                            (receipts
                                .get(&(origin.package.as_str().to_owned(), id))
                                == Some(&ModelReceipt::Applied))
                            .then(|| format!("task/{key}"))
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            assert_eq!(effects, expected);
        }
        db.close().await;
    });
}
