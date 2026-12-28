//! Host receipts and the actual on-disk Luau transaction.

use std::path::Path;

use heiko_luau_plugins::{
    built_in,
    names::ISSUES,
    registry::Registry,
    runtime::load,
};
use heiko_ui_plugin::agents::{
    AgentId,
    work::{Brief, Request},
};
use serde_json::json;

async fn open(home: &Path) -> Registry {
    let loaded = load(ISSUES, built_in::files(ISSUES).unwrap())
        .await
        .unwrap();
    let registry = Registry::at(
        home.join("plugins"),
        home.join("disabled"),
        || {},
        heiko_luau_plugins::registry::Setup {
            built_in: vec![loaded],
            storage: Some(home.join("data")),
            ..Default::default()
        },
    );
    registry.load_built_in().await;
    registry
}

#[tokio::test]
async fn concurrent_retries_and_lost_receipts_create_one_local_issue() {
    let home = tempfile::tempdir().unwrap();
    let sender = AgentId::allocate();
    let recipient = AgentId::allocate();
    let request = Request {
        sender,
        key: "auth-42".to_string().try_into().unwrap(),
    };
    let brief: Brief = serde_json::from_value(json!({
        "title":"Review #42","description":"Check the client.","criteria":["Cover timeouts"]
    })).unwrap();

    let host = open(home.path()).await;
    let tracker = host.tracker();
    let deliver = || tracker.file(recipient, &request, &brief);
    let (first, retry) = tokio::join!(deliver(), deliver());
    let id = first.unwrap();
    assert_eq!(retry.unwrap(), id);
    host.stores().close().await;
    drop(host);
    assert!(deliver().await.is_err());

    // The host did not durably receive either answer.
    let host = open(home.path()).await;
    let tracker = host.tracker();
    assert_eq!(tracker.file(recipient, &request, &brief).await.unwrap(), id);
    let changed =
        serde_json::from_value(json!({"title":"Do something else"})).unwrap();
    let collision = tracker
        .file(recipient, &request, &changed)
        .await
        .unwrap_err();
    assert!(
        collision.to_string().contains("different work"),
        "{collision:#}"
    );

    let store = host
        .stores()
        .of(ISSUES, &recipient.scope().to_string())
        .await
        .unwrap();
    let session = store.session().await;
    let rows = session.list("issue/").await.unwrap();
    assert_eq!(rows.len(), 1);
    let issue = &rows[0].1;
    assert_eq!(issue["id"], id.as_str());
    assert_eq!(issue["request"], json!(request));
    assert_eq!(issue["criteria"][0]["text"], "Cover timeouts");
    assert_eq!(issue["column"], "ready");
    assert_eq!(session.get("rev").await.unwrap(), Some(json!(1)));
    let other = host
        .stores()
        .of(ISSUES, &sender.scope().to_string())
        .await
        .unwrap();
    assert!(
        other
            .session()
            .await
            .list("issue/")
            .await
            .unwrap()
            .is_empty()
    );
    drop(session);
    // A different sender can independently use the same key.
    let other = Request {
        sender: AgentId::allocate(),
        ..request
    };
    assert_ne!(tracker.file(recipient, &other, &brief).await.unwrap(), id);
    assert_eq!(store.session().await.list("issue/").await.unwrap().len(), 2);
    host.stores().close().await;
}
