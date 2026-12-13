use std::{
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

use heiko_ui_client::{PackageId, RecordId, read::Record};
use serde_json::json;

use super::{
    tests::{host, operation},
    *,
};
use crate::{
    registry::client_authority::{
        Grant,
        tests::{caller, pin_with, policy},
    },
    runtime::{Files, Loaded, PLUGIN, load},
    store::Fuse,
};

const CONTRACT: &str = r#"
return {tasks = {
    version = 1, scope = "project", row = {title = "string", description = "string"},
    queries = {list = {returns = "rows", limit = 50}},
    commands = {edit = {target = "row", returns = "row",
        handler = "transaction", row_revision = "project",
        arguments = {title = "string", description = "string"},
    }},
}}
"#;

const PROVIDER: &str = r#"
local h = require("heiko")
local function change(store, id, args)
    assert(type(args.title) == "string" and string.find(args.title, "%S"), "a title is a text")
    local key = "issue/" .. id
    local issue = assert(store.get(key))
    issue.title = args.title
    issue.description = args.description
    store.put(key, issue)
    store.bump()
    return issue
end
return h.plugin({
    uses = {store = true},
    services = {tasks = {
        records = {prefix = "issue/"}, queries = {list = h.records.list},
        commands = {edit = function(row, args, store)
            return change(store, row.id, args)
        end},
    }},
    actions = {
        legacy_edit = function(args)
            return h.store.transact(function(store)
                store.get("rev")
                return change(store, args.id, args)
            end)
        end,
        legacy_delete = function(args)
            return h.store.transact(function(store)
                store.get("rev")
                store.delete("issue/" .. args.id)
                store.bump()
            end)
        end,
        legacy_recreate = function(args)
            return h.store.transact(function(store)
                store.get("rev")
                store.put("issue/" .. args.id, args)
                store.bump()
            end)
        end,
    },
})
"#;

async fn fixture(path: &Path) -> (Registry, Loaded) {
    let (registry, _) = host(path, Fuse::never()).await;
    let files = Files::from_paths(
        &[
            ("heiko.toml".into(), b"name = \"first\"\nversion = \"1.0.0\"\ndescription = \"Legacy issue rows\"\ncontract = \"src/contract.luau\"\n".to_vec()),
            ("src/contract.luau".into(), CONTRACT.as_bytes().to_vec()),
            ("src/plugin.luau".into(), PROVIDER.as_bytes().to_vec()),
        ],
        PLUGIN,
    ).unwrap();
    let loaded = load("first", files).await.unwrap();
    registry.0.state.write().unwrap().active[0].loaded = loaded.clone();
    let mut policy = policy();
    for project in ["work", "home"] {
        policy.grants.insert(Grant {
            principal: "owner".to_owned(),
            caller: PackageId::new("layout"),
            project: project.to_owned(),
            provider: PackageId::new("first"),
            service: "checklist.tasks".to_owned(),
            operation: Operation::Command("edit".to_owned()),
        });
    }
    registry.set_client_service_policy(policy);
    (registry, loaded)
}

fn original() -> Value {
    json!({"id":"a","title":"First","description":"Original","updated":1_000,"private":"excluded"})
}

async fn seed(registry: &Registry, project: &str) {
    let store = registry.stores().of("first", project).await.unwrap();
    let mut session = store.session().await;
    session.put("issue/a", original());
    session.put("rev", json!(7));
    session.commit().await.unwrap();
}

fn edit_base_call(provider: &Loaded, project: &str) -> Call {
    Call {
        project: project.to_owned(),
        pin: pin_with(provider, &["edit"]),
        operation: Operation::Command("edit".to_owned()),
        arguments: json!({}),
    }
}

async fn read(registry: &Registry, provider: &Loaded, project: &str) -> Record {
    registry
        .client_edit_base(
            caller("owner"),
            edit_base_call(provider, project),
            &RecordId::new("a"),
        )
        .await
        .unwrap()
        .unwrap()
}

fn edit(provider: &Loaded, base: &str, title: &str) -> Frozen {
    let op = operation(
        provider,
        "edit",
        [
            ("title".into(), json!(title)),
            ("description".into(), json!("Updated description")),
        ]
        .into(),
    );
    let mut wire: Value = serde_json::from_slice(op.bytes()).unwrap();
    wire["target"]["revision"] = json!(base);
    Frozen::decode(&serde_json::to_vec(&wire).unwrap()).unwrap()
}

async fn submit(registry: &Registry, op: &Frozen) -> Outcome {
    let caller = caller("owner");
    assert_eq!(
        registry
            .reserve_records_operation(&caller, op)
            .await
            .unwrap(),
        Outcome::Accepted
    );
    registry
        .execute_records_operation(&caller, op.request().id)
        .await
        .unwrap()
        .unwrap()
}

async fn snapshot(registry: &Registry) -> (Value, Value) {
    let store = registry.stores().of("first", "work").await.unwrap();
    let session = store.session().await;
    (
        session.get("issue/a").await.unwrap().unwrap(),
        session.get("rev").await.unwrap().unwrap(),
    )
}

#[tokio::test]
async fn client_issue_base_rejects_stale_missing_and_foreign_project_revisions()
{
    use heiko_ui_client::read::FieldValue;

    let dir = tempfile::tempdir().unwrap();
    let (registry, provider) = fixture(dir.path()).await;
    seed(&registry, "work").await;
    seed(&registry, "home").await;

    let read_a = read(&registry, &provider, "work").await;
    let read_b = read(&registry, &provider, "work").await;
    assert_eq!(read_a, read_b);
    assert_eq!(read_a.reference.id.as_str(), "a");
    assert_eq!(
        read_a.fields,
        [
            ("title".into(), FieldValue::String("First".into())),
            ("description".into(), FieldValue::String("Original".into())),
        ]
        .into()
    );

    let home = read(&registry, &provider, "home").await;
    assert_ne!(home.reference.revision, read_a.reference.revision);
    assert!(matches!(
        submit(
            &registry,
            &edit(&provider, home.reference.revision.as_str(), "Foreign base")
        )
        .await,
        Outcome::Conflict { .. },
    ));
    assert_eq!(snapshot(&registry).await, (original(), json!(7)));
    assert!(
        registry
            .client_edit_base(
                caller("guest"),
                edit_base_call(&provider, "work"),
                &RecordId::new("a")
            )
            .await
            .is_err()
    );

    let first = edit(&provider, read_a.reference.revision.as_str(), "Author A");
    let mut missing: Value = serde_json::from_slice(first.bytes()).unwrap();
    missing["target"]
        .as_object_mut()
        .unwrap()
        .remove("revision");
    assert!(Frozen::decode(&serde_json::to_vec(&missing).unwrap()).is_err());

    let Outcome::Applied { resource } = submit(&registry, &first).await else {
        panic!("the current base must commit");
    };
    let updated = read(&registry, &provider, "work").await;
    assert_eq!(resource.record, updated.reference);
    assert_ne!(updated.reference.revision, read_a.reference.revision);
    let after_a = snapshot(&registry).await;
    assert_eq!(after_a.1, 8);
    assert_eq!(after_a.0["updated"], original()["updated"]);
    assert_eq!(after_a.0["title"], "Author A");
    assert_eq!(after_a.0["description"], "Updated description");
    assert_eq!(after_a.0["private"], "excluded");
    assert_eq!(
        submit(
            &registry,
            &edit(
                &provider,
                read_b.reference.revision.as_str(),
                "Stale author B"
            )
        )
        .await,
        Outcome::Conflict {
            current: Some(resource)
        },
    );
    assert_eq!(snapshot(&registry).await, after_a);

    assert_eq!(
        submit(
            &registry,
            &edit(&provider, updated.reference.revision.as_str(), "  ")
        )
        .await,
        Outcome::Invalid,
    );
    assert_eq!(snapshot(&registry).await, after_a);
}

#[tokio::test]
async fn client_issue_base_rechecks_frozen_revision_after_an_intervening_legacy_edit()
 {
    let dir = tempfile::tempdir().unwrap();
    let (registry, provider) = fixture(dir.path()).await;
    seed(&registry, "work").await;
    let base = read(&registry, &provider, "work").await;
    let command =
        edit(&provider, base.reference.revision.as_str(), "First attempt");
    let id = command.request().id;
    let origin = caller("owner");
    assert_eq!(
        registry
            .reserve_records_operation(&origin, &command)
            .await
            .unwrap(),
        Outcome::Accepted
    );
    let (legacy, _) = fixture(dir.path()).await;
    let stores = registry.stores();
    let index = stores.client_operations().await.unwrap();
    let entry = index.client_receipt(&origin, id).await.unwrap().unwrap();
    let project = stores.of("first", "work").await.unwrap();
    let attempts = AtomicUsize::new(0);

    let terminal = retry_client_transaction(|| project.complete_client_transaction(
        &origin, &entry,
        async |transaction| {
            let result = registry.complete_records_attempt(super::Access::Policy, &origin, &entry, transaction).await?;
            if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                assert!(matches!(result, Completion::Applied { .. }));
                legacy.project_action("first", "work", "legacy_edit", json!({
                    "id":"a", "title":"Legacy change", "description":"Legacy description",
                }), None, None).await.unwrap();
            }
            Ok(result)
        },
    )).await.unwrap();
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    let current = read(&registry, &provider, "work").await;
    let Outcome::Conflict {
        current: Some(resource),
    } = &terminal
    else {
        panic!("{terminal:?}")
    };
    assert_eq!(resource.record, current.reference);
    assert_eq!(
        registry
            .execute_records_operation(&origin, id)
            .await
            .unwrap(),
        Some(terminal)
    );
    let after = snapshot(&registry).await;
    assert_eq!(after.0["title"], "Legacy change");
    assert_eq!(after.0["description"], "Legacy description");
    assert_eq!(after.0["updated"], original()["updated"]);
    assert_eq!(after.1, 8);
}

#[tokio::test]
async fn client_issue_base_does_not_reuse_a_deleted_and_recreated_issue_revision()
 {
    let dir = tempfile::tempdir().unwrap();
    let (registry, provider) = fixture(dir.path()).await;
    seed(&registry, "work").await;
    let base = read(&registry, &provider, "work").await;
    registry
        .project_action(
            "first",
            "work",
            "legacy_delete",
            json!({"id":"a"}),
            None,
            None,
        )
        .await
        .unwrap();
    assert!(
        registry
            .client_edit_base(
                caller("owner"),
                edit_base_call(&provider, "work"),
                &RecordId::new("a")
            )
            .await
            .unwrap()
            .is_none()
    );
    registry
        .project_action(
            "first",
            "work",
            "legacy_recreate",
            original(),
            None,
            None,
        )
        .await
        .unwrap();
    let reincarnated = read(&registry, &provider, "work").await;
    assert_eq!(reincarnated.fields, base.fields);
    assert_ne!(reincarnated.reference.revision, base.reference.revision);
    assert!(matches!(
        submit(
            &registry,
            &edit(
                &provider,
                base.reference.revision.as_str(),
                "Old incarnation"
            )
        )
        .await,
        Outcome::Conflict { .. }
    ));
    assert_eq!(snapshot(&registry).await, (original(), json!(9)));
}
