//! Shared helpers for the `heiko-remote` integration test binary.

use std::{path::Path, sync::Arc, time::Duration};

use heiko_remote::{
    Address,
    Clock,
    Payload,
    ReplicaId,
    Server,
    ServerConfig,
    ServerEvent,
    ServerHandle,
    SystemClock,
    client,
};
use tokio::sync::mpsc::UnboundedReceiver;

pub(crate) fn p<T: serde::Serialize + ?Sized>(v: &T) -> Payload {
    Payload::encode_wire(v).unwrap()
}

pub(crate) fn loopback(port: u16) -> Address {
    Address {
        host: "127.0.0.1".into(),
        port,
    }
}

pub(crate) async fn start_server_with_clock(
    dir: &Path,
    clock: Arc<dyn Clock>,
) -> (ServerHandle, UnboundedReceiver<ServerEvent>, Address) {
    let (handle, events) = Server::start(ServerConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        dir: dir.to_owned(),
        host: "desk".into(),
        clock,
    })
    .await
    .unwrap();
    let address = loopback(handle.local_addr().port());
    (handle, events, address)
}

pub(crate) async fn start_server(
    dir: &Path,
) -> (ServerHandle, UnboundedReceiver<ServerEvent>, Address) {
    start_server_with_clock(dir, Arc::new(SystemClock)).await
}

pub(crate) async fn pair_with_snapshot(
    handle: &ServerHandle,
    events: &mut UnboundedReceiver<ServerEvent>,
    address: &Address,
    name: &str,
    replica: ReplicaId,
    snapshot: Vec<Payload>,
    wait: Duration,
) -> (client::Connection, client::Credentials) {
    let code = handle.pairing_code(address.clone());
    let (conn, creds) =
        client::pair(address, code.fingerprint, &code.secret, name, replica)
            .await
            .unwrap();
    loop {
        let event = tokio::time::timeout(wait, events.recv())
            .await
            .expect("an event in time")
            .expect("the server runs");
        if let ServerEvent::NeedSnapshot { conn: cid, device } = event {
            assert_eq!(device.name, name);
            handle.snapshot(cid, snapshot);
            break;
        }
    }
    (conn, creds)
}
