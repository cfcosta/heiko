use std::sync::Arc;

use super::*;
use crate::{
    ClientReplyError,
    ClientReplyTarget,
    ConnId,
    Payload,
    Server,
    ServerConfig,
    ServerEvent,
    ServerHandle,
    SystemClock,
};

struct Host {
    handle: ServerHandle,
    events: tokio::sync::mpsc::UnboundedReceiver<ServerEvent>,
    address: Address,
    _temporary: tempfile::TempDir,
}

impl Host {
    async fn start() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let (handle, events) = Server::start(ServerConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            dir: temporary.path().to_owned(),
            host: "test-host".to_owned(),
            clock: Arc::new(SystemClock),
        })
        .await
        .unwrap();
        let address = Address {
            host: "127.0.0.1".to_owned(),
            port: handle.local_addr().port(),
        };
        Self {
            handle,
            events,
            address,
            _temporary: temporary,
        }
    }

    async fn event(&mut self) -> ServerEvent {
        timeout(Duration::from_secs(5), async {
            loop {
                let event =
                    self.events.recv().await.expect("the host is running");
                if matches!(
                    event,
                    ServerEvent::NeedSnapshot { .. } | ServerEvent::Up { .. }
                ) {
                    return event;
                }
            }
        })
        .await
        .expect("server event timed out")
    }

    async fn snapshot(&mut self, connection: &mut Connection) -> (ConnId, u64) {
        let ServerEvent::NeedSnapshot { conn, device } = self.event().await
        else {
            panic!("expected a snapshot request");
        };
        assert_eq!(device.id, connection.device());
        let body = Payload::from(b"public snapshot".to_vec());
        self.handle.snapshot(conn, vec![body.clone()]);
        let Down::Snapshot { seq, bodies } = recv(connection).await else {
            panic!("expected a snapshot, with no private reply");
        };
        assert_eq!(bodies, [body]);
        (conn, seq)
    }

    async fn pair(
        &mut self,
    ) -> (Connection, Credentials, ReplicaId, ConnId, u64) {
        let code = self.handle.pairing_code(self.address.clone());
        let replica = ReplicaId::random();
        let (mut connection, credentials) = pair(
            &self.address,
            code.fingerprint,
            &code.secret,
            "phone",
            replica,
        )
        .await
        .unwrap();
        let (conn, seq) = self.snapshot(&mut connection).await;
        (connection, credentials, replica, conn, seq)
    }

    async fn request(
        &mut self,
        phone: &Connection,
    ) -> (ConnId, ClientReplyTarget) {
        let body = Payload::from(b"query".to_vec());
        phone
            .sender()
            .send(Up::Ephemeral { body: body.clone() })
            .unwrap();
        let ServerEvent::Up {
            conn,
            dot: None,
            device,
            body: received,
            client: None,
        } = self.event().await
        else {
            panic!("expected an ephemeral query");
        };
        assert_eq!(device.id, phone.device());
        assert_eq!(received, body);
        let target = self
            .handle
            .client_reply_target(conn, &device.id)
            .await
            .unwrap();
        (conn, target)
    }
}

async fn recv(phone: &mut Connection) -> Down {
    timeout(Duration::from_secs(5), phone.recv())
        .await
        .expect("frame timed out")
        .unwrap()
        .expect("phone remains connected")
}

#[tokio::test]
async fn client_targeted_reply_is_private_bounded_and_absent_from_resume() {
    let mut host = Host::start().await;
    let (mut asking, creds, replica, asking_conn, baseline) = host.pair().await;
    let (mut other, other_creds, _, _, _) = host.pair().await;

    let (mut legacy, _) = open(
        &creds.address,
        creds.fingerprint,
        &Hello::Resume {
            version: VERSION,
            capabilities: Capabilities::default(),
            replica,
            token: creds.token.clone(),
            last: None,
        },
    )
    .await
    .unwrap();
    let (legacy_conn, _) = host.snapshot(&mut legacy).await;
    assert_eq!(legacy.client_services(), None);
    assert_eq!(
        host.handle
            .client_reply_target(legacy_conn, &creds.device)
            .await,
        Err(ClientReplyError::Unavailable),
    );
    assert_eq!(
        host.handle
            .client_reply_target(asking_conn, &other_creds.device)
            .await,
        Err(ClientReplyError::Unavailable),
    );
    let (conn, target) = host.request(&asking).await;
    assert_eq!(conn, asking_conn);

    let private = Payload::from(b"query reply canary".to_vec());
    host.handle
        .send_client_reply(target.clone(), 17, private.clone())
        .await
        .unwrap();
    let answer = recv(&mut asking).await;
    assert_eq!(answer.seq(), None);
    assert_eq!(
        answer,
        Down::ClientReply {
            correlation: 17,
            body: private
        }
    );
    let exactly_max = Payload::from(vec![91; wire::MAX_CLIENT_REPLY]);
    host.handle
        .send_client_reply(target.clone(), 18, exactly_max.clone())
        .await
        .unwrap();
    assert_eq!(
        recv(&mut asking).await,
        Down::ClientReply {
            correlation: 18,
            body: exactly_max
        }
    );
    assert_eq!(
        host.handle
            .send_client_reply(
                target.clone(),
                19,
                Payload::from(vec![91; wire::MAX_CLIENT_REPLY + 1]),
            )
            .await,
        Err(ClientReplyError::TooLarge {
            limit: wire::MAX_CLIENT_REPLY,
            size: wire::MAX_CLIENT_REPLY + 1,
        }),
    );

    let public = Down::Message {
        seq: baseline + 1,
        body: Payload::from(b"public update".to_vec()),
    };
    let Down::Message { body, .. } = &public else {
        unreachable!()
    };
    host.handle.broadcast(body.clone());
    for socket in [&mut asking, &mut legacy, &mut other] {
        assert_eq!(recv(socket).await, public);
    }
    let cursor = asking.cursor(baseline);
    drop(asking);
    timeout(Duration::from_secs(5), async {
        while host
            .handle
            .client_reply_target(asking_conn, &creds.device)
            .await
            .is_ok()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("server observed the requested socket disconnect");
    assert_eq!(
        host.handle
            .send_client_reply(target, 20, Payload::from(vec![31]))
            .await,
        Err(ClientReplyError::Unavailable),
    );

    let mut fresh = resume(&creds, replica, Some(cursor)).await.unwrap();
    assert!(fresh.resumed());
    assert_eq!(recv(&mut fresh).await, public);
    let (fresh_conn, fresh_target) = host.request(&fresh).await;
    assert_ne!(fresh_conn, asking_conn);
    let response = Payload::from(b"repeat query".to_vec());
    host.handle
        .send_client_reply(fresh_target.clone(), 21, response.clone())
        .await
        .unwrap();
    assert_eq!(
        recv(&mut fresh).await,
        Down::ClientReply {
            correlation: 21,
            body: response
        }
    );
    assert!(host.handle.revoke(&creds.device).await.unwrap());
    assert_eq!(
        host.handle
            .send_client_reply(fresh_target, 22, Payload::from(vec![32]))
            .await,
        Err(ClientReplyError::Unavailable),
    );
    let (_new_phone, _, _, _, seq) = host.pair().await;
    assert_eq!(seq, baseline + 1);
}

#[tokio::test]
async fn client_authenticated_origin_requires_a_negotiated_stream() {
    let mut host = Host::start().await;
    let (mut phone, creds, replica, _, _) = host.pair().await;
    let (mut legacy, _) = open(
        &creds.address,
        creds.fingerprint,
        &Hello::Resume {
            version: VERSION,
            capabilities: Capabilities::default(),
            replica,
            token: creds.token.clone(),
            last: None,
        },
    )
    .await
    .unwrap();
    let (legacy_conn, _) = host.snapshot(&mut legacy).await;
    assert_eq!(legacy.client_services(), None);

    let private = Payload::from(vec![91]);
    for id in [None, Some(1)] {
        legacy
            .sender()
            .send(Up::Client {
                id,
                body: private.clone(),
            })
            .unwrap();
    }
    let marker = Payload::from(vec![92]);
    legacy
        .sender()
        .send(Up::Ephemeral {
            body: marker.clone(),
        })
        .unwrap();
    let ServerEvent::Up {
        conn,
        body,
        dot,
        client,
        ..
    } = host.event().await
    else {
        panic!("the legacy marker was not dispatched");
    };
    assert_eq!(conn, legacy_conn);
    assert_eq!(body, marker);
    assert_eq!(dot, None);
    assert_eq!(client, None);

    phone
        .sender()
        .send(Up::Client {
            id: Some(1),
            body: private.clone(),
        })
        .unwrap();
    let ServerEvent::Up {
        conn,
        device,
        body,
        dot: Some(dot),
        client: Some(target),
    } = host.event().await
    else {
        panic!("the real durable client request was lost");
    };
    assert_eq!(body, private);
    assert_eq!(dot, crate::Dot::new(replica, 1));
    assert_eq!(device.id, creds.device);
    assert_ne!(conn, legacy_conn);
    host.handle.ack_up(dot);
    assert_eq!(recv(&mut phone).await, Down::Ack { up: 1 });
    host.handle
        .send_client_reply(target, 14, private.clone())
        .await
        .unwrap();
    assert_eq!(
        recv(&mut phone).await,
        Down::ClientReply {
            correlation: 14,
            body: private
        }
    );
}
