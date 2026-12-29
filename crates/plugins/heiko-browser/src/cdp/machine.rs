//! One socket task owns request ordering and the attachment cache.
//! Dropping it closes every outstanding reply channel.

use std::collections::HashMap;

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::wire::{Event, Frame, Request, Session};

type Reply<T> = oneshot::Sender<Result<T>>;

pub(crate) enum Command {
    Call {
        method: String,
        params: Value,
        session: Option<String>,
        reply: Reply<Value>,
    },
    Attach {
        target: String,
        reply: Reply<String>,
    },
    Close,
}

enum Pending {
    Call {
        session: Option<String>,
        reply: Reply<Value>,
    },
    Attach {
        target: String,
        waiting: Vec<Reply<String>>,
    },
}

#[derive(Default)]
pub(crate) struct Connection {
    next: u64,
    pending: HashMap<u64, Pending>,
    attached: HashMap<String, Session>,
}

impl Connection {
    pub(crate) fn call(
        &mut self,
        method: String,
        params: Value,
        session_id: Option<String>,
        reply: Reply<Value>,
    ) -> Request {
        self.next += 1;
        let id = self.next;
        self.pending.insert(
            id,
            Pending::Call {
                session: session_id.clone(),
                reply,
            },
        );
        Request {
            id,
            method,
            params,
            session_id,
        }
    }

    pub(crate) fn attach(
        &mut self,
        target: String,
        reply: Reply<String>,
    ) -> Option<Request> {
        if let Some(session) = self.attached.get(&target) {
            let _ = reply.send(Ok(session.id().to_owned()));
            return None;
        }
        for pending in self.pending.values_mut() {
            if let Pending::Attach {
                target: other,
                waiting,
            } = pending
                && *other == target
            {
                waiting.push(reply);
                return None;
            }
        }
        self.next += 1;
        let id = self.next;
        let params = json!({"targetId":target, "flatten":true});
        self.pending.insert(
            id,
            Pending::Attach {
                target,
                waiting: vec![reply],
            },
        );
        Some(Request {
            id,
            method: "Target.attachToTarget".into(),
            params,
            session_id: None,
        })
    }

    pub(crate) fn receive(&mut self, frame: Frame) -> Result<()> {
        let (id, result) = match frame {
            Frame::Success { id, result, .. } => (id, Ok(result)),
            Frame::Failure { id, error, .. } => (id, Err(error.into())),
            Frame::Event {
                method: Event::Detached,
                params,
                ..
            } => {
                self.detach(serde_json::from_value::<Session>(params)?.id());
                return Ok(());
            }
            Frame::Event { .. } => return Ok(()),
        };
        match self.pending.remove(&id) {
            Some(Pending::Call { reply, .. }) => {
                let _ = reply.send(result);
            }
            Some(Pending::Attach { target, waiting }) => {
                let result = result.and_then(|value| {
                    let session: Session = serde_json::from_value(value)?;
                    let id = session.id().to_owned();
                    self.attached.insert(target, session);
                    Ok(id)
                });
                for reply in waiting {
                    let _ = reply.send(
                        result
                            .as_ref()
                            .cloned()
                            .map_err(|error| anyhow!("{error}")),
                    );
                }
            }
            // A detached session may still receive a late response.
            None => {}
        }
        Ok(())
    }

    fn detach(&mut self, detached: &str) {
        self.attached.retain(|_, session| session.id() != detached);
        let cancelled = self.pending.extract_if(|_, op| {
            matches!(op, Pending::Call { session: Some(session), .. } if session == detached)
        });
        for (_, pending) in cancelled {
            if let Pending::Call { reply, .. } = pending {
                let _ = reply.send(Err(anyhow!("browser tab detached")));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receive(connection: &mut Connection, frame: Value) {
        connection
            .receive(serde_json::from_value(frame).unwrap())
            .unwrap();
    }

    #[test]
    fn simultaneous_calls_share_the_attachment_and_can_retry_after_a_failure() {
        let mut c = Connection::default();
        for fail in [true, false] {
            let (a, mut first) = oneshot::channel();
            let (b, mut second) = oneshot::channel();
            let request = c.attach("tab".into(), a).unwrap();
            assert!(c.attach("tab".into(), b).is_none());
            if fail {
                receive(
                    &mut c,
                    json!({"id":request.id,"error":{"code":1,"message":"unavailable"}}),
                );
            } else {
                receive(
                    &mut c,
                    json!({"id":request.id,"result":{"sessionId":"new"}}),
                );
            }
            for reply in [&mut first, &mut second] {
                let outcome = reply.try_recv().unwrap();
                if fail {
                    assert!(
                        outcome
                            .unwrap_err()
                            .to_string()
                            .contains("unavailable")
                    );
                } else {
                    assert_eq!(outcome.unwrap(), "new");
                }
            }
        }
    }

    #[test]
    fn malformed_attachment_never_enters_the_cache() {
        let mut c = Connection::default();
        for result in
            [json!({}), json!({"sessionId":""}), json!({"sessionId":" "})]
        {
            let (reply, mut received) = oneshot::channel();
            let request = c.attach("tab".into(), reply).unwrap();
            receive(&mut c, json!({"id": request.id, "result": result}));
            assert!(received.try_recv().unwrap().is_err());
        }
    }

    #[test]
    fn detach_fails_only_the_affected_session_and_late_responses_are_ignored() {
        let mut c = Connection::default();
        let (a, mut old) = oneshot::channel();
        let (b, mut other) = oneshot::channel();
        let old_id = c.call("a".into(), json!({}), Some("old".into()), a).id;
        let other_id = c.call("b".into(), json!({}), Some("live".into()), b).id;
        receive(
            &mut c,
            json!({"method":"Target.detachedFromTarget","params":{"sessionId":"old"}}),
        );
        assert!(old.try_recv().unwrap().is_err());
        receive(&mut c, json!({"id":other_id,"result":{"done":true}}));
        receive(&mut c, json!({"id":old_id,"result":{}}));
        assert_eq!(other.try_recv().unwrap().unwrap(), json!({"done":true}));
    }
}
