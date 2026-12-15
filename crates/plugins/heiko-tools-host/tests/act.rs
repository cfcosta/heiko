//! heiko-tools' host half answering its cards: a `read` card's preview of
//! an artifact reads only the grants of its own run.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use serde_json::json;

#[test]
fn restarted_inspector_preview_reads_only_its_runs_grant() {
    use std::{io::Cursor, sync::Arc};

    use heiko_agent::tool::RunId;
    use heiko_artifacts::{Bytes, Quotas};
    use heiko_store::{Entry, NewRun, RunKind, TurnUsage};
    use heiko_tools_host::{Tools, ToolsHost};
    use heiko_ui_plugin::{
        HOST_RECORD,
        HostHalf as _,
        HostRecord,
        PluginHost as _,
        RepoCtx,
        Services,
        UnscopedHostCx,
    };
    use tokio_util::sync::CancellationToken;

    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = runtime
        .block_on(heiko_store_sqlite::open(dir.path().join("runs.db")))
        .unwrap();
    let bytes =
        Bytes::new(project.join("artifacts"), Quotas::default()).unwrap();
    let artifact = bytes
        .publish_reader(
            Cursor::new(b"preview after restart"),
            &CancellationToken::new(),
        )
        .unwrap();
    drop(bytes);
    for id in ["allowed", "other"] {
        runtime.block_on(async {
            store
                .create_run(&NewRun {
                    id,
                    workflow_id: None,
                    agent: "test",
                    kind: RunKind::Root,
                    model: "fake",
                    turns: 0,
                })
                .await
                .unwrap();
            store
                .append_turn(
                    id,
                    &[Entry::Plugin {
                        plugin: HOST_RECORD.into(),
                        body: json!(HostRecord {
                            project: heiko_ui_plugin::ProjectId(
                                "project".into()
                            ),
                            repos: vec![heiko_ui_plugin::RepoId("repo".into())],
                            ..HostRecord::default()
                        })
                        .to_string(),
                    }],
                    TurnUsage::default(),
                )
                .await
                .unwrap();
        });
    }
    runtime.block_on(store.append_turn("allowed", &[Entry::Plugin { plugin: heiko_tools::ui::NAME.into(),
        body: json!({"kind":"artifact_grant","artifact":artifact.clone(),"owner_run_id":"allowed","source":"read file","source_complete":true}).to_string()
    }], TurnUsage::default())).unwrap();
    let cx = UnscopedHostCx::new(
        store,
        runtime.handle().clone(),
        Services::default(),
        dir.path().into(),
        vec![heiko_ui_plugin::ProjectCtx::of_one(RepoCtx {
            id: heiko_ui_plugin::RepoId("repo".into()),
            project: heiko_ui_plugin::ProjectId("project".into()),
            remote: None,
            folder: None,
            name: "repo".into(),
            checkout: project.clone(),
            workspaces: project.clone(),
            dir: project,
        })],
        Arc::new(|_| {}),
    )
    .scoped(heiko_tools::ui::NAME, &[]);
    let tools = cx.runtime.block_on(Tools::new(&cx)).unwrap();
    let action = |run: &str| json!({"action":"read","run":RunId(run.into()),"id":artifact.id(),"offset":0,"encoding":"utf8"});
    let allowed = cx
        .runtime
        .block_on(ToolsHost.act(&tools, action("allowed"), &cx))
        .unwrap()
        .unwrap();
    assert_eq!(allowed["range"]["data"], "preview after restart");
    let denied = cx
        .runtime
        .block_on(ToolsHost.act(&tools, action("other"), &cx))
        .unwrap()
        .unwrap();
    assert!(denied["error"].as_str().unwrap().contains("not granted"));
}

#[test]
fn artifact_grants_service_publishes_only_validated_grants_under_heiko_tools() {
    use std::sync::{Arc, Mutex};

    use heiko_agent::tool::RunId;
    use heiko_store::{NewRun, RunKind};
    use heiko_tools::{
        ToolsUi,
        artifact_grant::{
            ArtifactGrant,
            ArtifactGrants,
            ArtifactMetadata,
            SERVICE,
            fold_grants,
        },
    };
    use heiko_tools_host::ToolsHost;
    use heiko_ui_plugin::{Push, Registry, Services, UnscopedHostCx};

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
    let run = RunId("run-1".into());
    runtime
        .block_on(store.create_run(&NewRun {
            id: &run.0,
            workflow_id: None,
            agent: "test",
            kind: RunKind::Root,
            model: "fake",
            turns: 0,
        }))
        .unwrap();
    let pushes: Arc<Mutex<Vec<Push>>> = Arc::default();
    let heard = pushes.clone();
    let cx = UnscopedHostCx::new(
        store.clone(),
        runtime.handle().clone(),
        Services::default(),
        tempfile::tempdir().unwrap().path().to_path_buf(),
        Vec::new(),
        Arc::new(move |push| heard.lock().unwrap().push(push)),
    );
    let registry = Registry::new().with_host(ToolsUi, ToolsHost);
    let plugin = registry.plugins().next().unwrap();
    let state = runtime.block_on(plugin.host(&cx)).unwrap();
    let services = plugin.provide(&state, Services::default());

    // Undeclared consumer does not get the service.
    assert!(
        services
            .scoped("other", &[])
            .get::<ArtifactGrants>()
            .is_none()
    );

    // Declared consumer gets the service.
    let declared = services.scoped("heiko-agents", &[SERVICE.to_owned()]);
    let grants = declared.get::<ArtifactGrants>().expect("service offered");

    let valid = ArtifactGrant {
        artifact: ArtifactMetadata {
            id: "0199b283-f06a-722b-8c75-476700ee3488".into(),
            digest: "a".repeat(64),
            size_bytes: 12,
        },
        owner_run_id: "run-1".into(),
        source: "heiko-agents event".into(),
        source_complete: Some(true),
    };
    runtime.block_on(grants.grant(&run, valid.clone())).unwrap();

    // Empty owner or source is rejected.
    let mut bad = valid.clone();
    bad.source = String::new();
    assert!(runtime.block_on(grants.grant(&run, bad)).is_err());

    // Stored under heiko-tools and folds back cleanly.
    let raw: Vec<serde_json::Value> = runtime
        .block_on(store.records(&run.0, heiko_tools::ui::NAME))
        .unwrap()
        .into_iter()
        .map(|s| serde_json::from_str(&s).unwrap())
        .collect();
    let folded = fold_grants(&raw).unwrap();
    assert_eq!(folded.get(&valid.artifact.id), Some(&valid));
    let pushed = pushes.lock().unwrap();
    assert_eq!(pushed.len(), 1);
    assert!(matches!(
        &pushed[0],
        Push::Record { plugin, .. } if plugin == heiko_tools::ui::NAME
    ));
}
