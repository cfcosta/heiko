use std::path::Path;

use heiko_ui_client::PackageId;
use serde_json::json;

use super::{
    tests::{host, operation, record},
    *,
};
use crate::{
    registry::client_authority::{
        Grant,
        tests::{caller, policy},
    },
    runtime::{Files, Loaded, PLUGIN, load},
    store::{Fuse, Kv, Stores},
};

const HANDLER: &str = r#"
        attempts += 1
        assert(attempts == 1)
        local before = tx.get("rev")
        local key = "task/" .. row.id
        local rows = tx.list("task/")
        assert(#rows == 2 and rows[1].key == key)
        local current = tx.get(key)
        current.title = args.title
        current.description = args.description
        tx.put(key, current)
        assert(tx.get(key).title == args.title)
        assert(tx.bump() == before + 1)
        RETURN_VALUE
"#;

async fn fixture(
    path: &Path,
    body: &str,
    fuse: std::sync::Arc<Fuse>,
) -> (Registry, Loaded) {
    let (registry, _) = host(path, fuse).await;
    let contract = br#"
return {tasks = {
    version = 1, scope = "project", row = {title = "string", description = "string"},
    queries = {list = {returns = "rows", limit = 50}},
    commands = {edit = {target = "row", returns = "row", handler = "transaction",
        arguments = {title = "string", description = "string"},
    }},
}}
"#;
    let code = r#"
local h = require("heiko")
local attempts = 0
return h.plugin({uses = {store=true}, services = {tasks = {
    records = {prefix = "task/"}, queries = {list = h.records.list},
    commands = {edit = function(row, args, tx)
HANDLER
    end},
}}})
"#
    .replace("HANDLER", body);
    let files = Files::from_paths(
        &[
            ("heiko.toml".into(), b"name = \"first\"\nversion = \"1.0.0\"\ndescription = \"Scoped transaction\"\ncontract = \"src/contract.luau\"\n".to_vec()),
            ("src/contract.luau".into(), contract.to_vec()),
            ("src/plugin.luau".into(), code.into_bytes()),
        ],
        PLUGIN,
    ).unwrap();
    let provider = load("first", files).await.unwrap();
    registry.0.state.write().unwrap().active[0].loaded = provider.clone();
    let mut policy = policy();
    policy.grants.insert(Grant {
        principal: "owner".to_owned(),
        caller: PackageId::new("layout"),
        project: "work".to_owned(),
        provider: PackageId::new("first"),
        service: "checklist.tasks".to_owned(),
        operation: Operation::Command("edit".to_owned()),
    });
    registry.set_client_service_policy(policy);
    (registry, provider)
}

async fn seed(registry: &Registry) {
    let kv = registry.stores().of("first", "work").await.unwrap();
    let mut session = kv.session().await;
    session.put("rev", json!(7));
    session.put("task/a", json!({"id":"a","revision":"base","title":"A","description":"Original"}));
    session.put("task/b", json!({"id":"b","revision":"peer","title":"B","description":"Leave this row"}));
    session.put("private/canary", json!("private marker"));
    session.commit().await.unwrap();
}

fn edit(provider: &Loaded) -> Frozen {
    operation(
        provider,
        "edit",
        [
            ("title".into(), json!("Edited")),
            ("description".into(), json!("New description")),
        ]
        .into(),
    )
}

async fn last_revision(registry: &Registry) -> Value {
    registry
        .stores()
        .of("first", "work")
        .await
        .unwrap()
        .session()
        .await
        .get("rev")
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn client_custom_transaction_retries_real_snapshot_conflict_and_reopens_one_receipt()
 {
    let dir = tempfile::tempdir().unwrap();
    let handler = HANDLER.replace("RETURN_VALUE", "return current");
    let (registry, provider) =
        fixture(dir.path(), &handler, Fuse::never()).await;
    seed(&registry).await;
    let origin = caller("owner");
    let op = edit(&provider);
    let id = op.request().id;
    assert_eq!(
        registry
            .reserve_records_operation(&origin, &op)
            .await
            .unwrap(),
        Outcome::Accepted
    );

    let stores = registry.stores();
    let project = stores.of("first", "work").await.unwrap();
    let ledger = stores.client_operations().await.unwrap();
    let entry = ledger.client_receipt(&origin, id).await.unwrap().unwrap();
    let other = Kv::open(&dir.path().join("first/work.db"), Fuse::never())
        .await
        .unwrap();
    let other = std::sync::Arc::new(other);
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    let attempts = AtomicUsize::new(0);
    let planned = Mutex::new(Vec::new());
    let outcome = retry_client_transaction(|| {
        project.complete_client_transaction(
            &origin,
            &entry,
            async |transaction| {
                let staged = registry
                    .complete_records_attempt(
                        super::Access::Policy,
                        &origin,
                        &entry,
                        transaction,
                    )
                    .await?;
                let Completion::Applied {
                    revision: Some(version),
                    ..
                } = &staged
                else {
                    panic!("fixture must stage a row and revision");
                };
                planned.lock().unwrap().push(*version);
                if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                    let mut competing_write = other.session().await;
                    competing_write.put("rev", json!(11));
                    competing_write.commit().await.unwrap();
                }
                Ok(staged)
            },
        )
    })
    .await
    .unwrap();
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert_eq!(planned.into_inner().unwrap(), [8, 12]);
    let Outcome::Applied { resource } = &outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(
        record(&registry).await["revision"],
        resource.record.revision.as_str()
    );
    assert_eq!(record(&registry).await["title"], "Edited");
    assert_eq!(last_revision(&registry).await, 12);
    drop(project);
    drop(stores);
    drop(ledger);
    drop(registry);
    drop(other);

    let (reopened, _) = fixture(dir.path(), &handler, Fuse::never()).await;
    assert_eq!(
        reopened
            .execute_records_operation(&origin, id)
            .await
            .unwrap(),
        Some(outcome.clone())
    );
    assert_eq!(
        reopened
            .execute_records_operation(&origin, id)
            .await
            .unwrap(),
        Some(outcome)
    );
    let store = reopened.stores().of("first", "work").await.unwrap();
    let snapshot = store.session().await;
    assert_eq!(snapshot.get("rev").await.unwrap(), Some(json!(12)));
    assert_eq!(snapshot.get("task/b").await.unwrap().unwrap()["title"], "B");
    assert_eq!(
        snapshot.get("private/canary").await.unwrap(),
        Some(json!("private marker"))
    );
}

#[tokio::test]
async fn client_custom_transaction_rolls_back_domain_and_receipt_at_each_write_fence()
 {
    for cut in 0..=3 {
        let dir = tempfile::tempdir().unwrap();
        let handler = HANDLER.replace("RETURN_VALUE", "return current");
        let (registry, provider) =
            fixture(dir.path(), &handler, Fuse::never()).await;
        seed(&registry).await;
        let origin = caller("owner");
        let op = edit(&provider);
        let id = op.request().id;
        assert_eq!(
            registry
                .reserve_records_operation(&origin, &op)
                .await
                .unwrap(),
            Outcome::Accepted
        );
        let failed = registry.with_stores(std::sync::Arc::new(
            Stores::at(dir.path().to_owned()).with_fuse(Fuse::after(cut)),
        ));
        assert!(
            matches!(
                failed.execute_records_operation(&origin, id).await,
                Err(Error::Storage(_))
            ),
            "cut {cut}"
        );
        drop(failed);

        let (reopened, _) = fixture(dir.path(), &handler, Fuse::never()).await;
        let store = reopened.stores().of("first", "work").await.unwrap();
        assert!(
            store.client_receipt(&origin, id).await.unwrap().is_none(),
            "cut {cut}"
        );
        assert_eq!(record(&reopened).await["title"], "A");
        assert_eq!(last_revision(&reopened).await, 7);
        let result = reopened
            .execute_records_operation(&origin, id)
            .await
            .unwrap();
        assert!(matches!(result, Some(Outcome::Applied { .. })));
        assert_eq!(
            reopened
                .execute_records_operation(&origin, id)
                .await
                .unwrap(),
            result
        );
        assert_eq!(record(&reopened).await["description"], "New description");
        assert_eq!(last_revision(&reopened).await, 8);
    }
}

#[tokio::test]
async fn client_custom_transaction_refuses_unrelated_keys_effects_and_unvalidated_returns()
 {
    let cases = [
        (
            "return {id = row.id}",
            "invalid return rolls back both writes",
        ),
        (
            r#"tx.put("private/canary", current); return current"#,
            "unrelated prefix",
        ),
        (
            r#"tx.put("task/b", current); return current"#,
            "foreign row",
        ),
        (
            r#"tx.get("client_receipts"); return current"#,
            "receipt metadata",
        ),
        (r#"tx.list(""); return current"#, "unbounded read"),
        (r#"tx.commit(); return current"#, "nested commit"),
        (
            r#"return h.http.get("https://invalid.example")"#,
            "external effect",
        ),
        (r#"tx.bump(); return current"#, "second bump"),
        (
            r#"current.revision = "forged"; tx.put(key, current); return current"#,
            "provider supplied revision",
        ),
    ];
    for (last, why) in cases {
        let dir = tempfile::tempdir().unwrap();
        let (registry, provider) = fixture(
            dir.path(),
            &HANDLER.replace("RETURN_VALUE", last),
            Fuse::never(),
        )
        .await;
        seed(&registry).await;
        let origin = caller("owner");
        let op = edit(&provider);
        let id = op.request().id;
        let store = registry.stores().of("first", "work").await.unwrap();
        let before = store.session().await.list("").await.unwrap();
        assert_eq!(
            registry
                .reserve_records_operation(&origin, &op)
                .await
                .unwrap(),
            Outcome::Accepted
        );
        for _ in 0..2 {
            assert_eq!(
                registry
                    .execute_records_operation(&origin, id)
                    .await
                    .unwrap(),
                Some(Outcome::Invalid),
                "{why}"
            );
        }
        assert_eq!(
            store.session().await.list("").await.unwrap(),
            before,
            "{why}"
        );
        assert_eq!(
            store
                .client_receipt(&origin, id)
                .await
                .unwrap()
                .unwrap()
                .outcome,
            Outcome::Invalid
        );
    }
}
