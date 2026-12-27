//! Sync sans-IO `statig` state machine for a CDP WebSocket connection.
//!
//! Models `Disconnected` / `Connected` / `Closed`, monotonic request IDs,
//! in-flight request tracking, a flat `target_id -> session_id` cache,
//! `Target.detachedFromTarget` eviction, disconnect cleanup failing in-flight
//! requests, and an explicit outgoing effects queue with zero I/O inside.

use std::collections::{BTreeMap, VecDeque};

use serde_json::{Value, json};
use statig::{
    Outcome::{self, Handled, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};

use super::wire::{CdpError, CdpEvent, CdpRequest, CdpResponse, IncomingFrame};

/// Public snapshot of the connection lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Disconnected,
    Connected,
    Closed,
}

/// Result of requesting a flat target attachment via [`CdpMachine::attach_target`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachOutcome {
    /// Target was already attached; reuse this `sessionId` without sending a frame.
    Cached(String),
    /// A `Target.attachToTarget` request with this ID was queued to send.
    Requested(u64),
}

/// Synchronous errors returned when an operation is invalid in the current state.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MachineError {
    #[error("CDP machine is disconnected")]
    Disconnected,
    #[error("CDP machine is closed")]
    Closed,
}

/// Reason an in-flight CDP request failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RequestFailure {
    #[error(transparent)]
    Protocol(#[from] CdpError),
    #[error("CDP transport disconnected: {reason}")]
    Disconnected { reason: String },
    #[error("CDP session detached: {session_id}")]
    SessionDetached { session_id: String },
    #[error("CDP connection closed")]
    Closed,
}

/// Explicit side effects emitted by [`CdpMachine`] for the I/O driver to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Encode and send this CDP request frame over the WebSocket.
    SendFrame(CdpRequest),
    /// Resolve the pending caller for `id` with `result`.
    Response { id: u64, result: Value },
    /// Fail the pending caller for `id` with `error`.
    RequestFailed { id: u64, error: RequestFailure },
    /// Deliver an unsolicited CDP event to subscribers.
    Event(CdpEvent),
    /// A response arrived for an unknown or already-completed request ID.
    UnknownResponse(CdpResponse),
    /// Close the underlying WebSocket transport.
    CloseTransport,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingKind {
    Command,
    AttachTarget { target_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingRequest {
    session_id: Option<String>,
    kind: PendingKind,
}

#[derive(Debug, Clone, Copy)]
enum Input {
    Connect,
    Disconnect,
    Close,
    SendRequest,
    AttachTarget,
    IncomingFrame,
}

struct DispatchCtx<'a> {
    reason: Option<String>,
    method: Option<String>,
    params: Option<Value>,
    session_id: Option<String>,
    target_id: Option<String>,
    frame: Option<IncomingFrame>,
    connect_result: Option<Result<(), MachineError>>,
    send_result: Option<Result<u64, MachineError>>,
    attach_result: Option<Result<AttachOutcome, MachineError>>,
    effects: &'a mut VecDeque<Effect>,
}

impl<'a> DispatchCtx<'a> {
    fn new(effects: &'a mut VecDeque<Effect>) -> Self {
        Self {
            reason: None,
            method: None,
            params: None,
            session_id: None,
            target_id: None,
            frame: None,
            connect_result: None,
            send_result: None,
            attach_result: None,
            effects,
        }
    }
}

struct CdpInner {
    next_id: u64,
    pending: BTreeMap<u64, PendingRequest>,
    /// Flat session cache: `target_id -> session_id`.
    sessions: BTreeMap<String, String>,
}

impl Default for CdpInner {
    fn default() -> Self {
        Self {
            next_id: 1,
            pending: BTreeMap::new(),
            sessions: BTreeMap::new(),
        }
    }
}

impl CdpInner {
    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .expect("CDP request ID overflow");
        id
    }

    fn fail_all_pending(
        &mut self,
        effects: &mut VecDeque<Effect>,
        make_err: impl Fn() -> RequestFailure,
    ) {
        let pending = std::mem::take(&mut self.pending);
        for (id, _) in pending {
            effects.push_back(Effect::RequestFailed {
                id,
                error: make_err(),
            });
        }
    }

    fn enqueue_request(
        &mut self,
        effects: &mut VecDeque<Effect>,
        session_id: Option<String>,
        method: String,
        params: Option<Value>,
        kind: PendingKind,
    ) -> u64 {
        let id = self.alloc_id();
        self.pending.insert(
            id,
            PendingRequest {
                session_id: session_id.clone(),
                kind,
            },
        );
        effects.push_back(Effect::SendFrame(CdpRequest::new(
            id, method, params, session_id,
        )));
        id
    }

    fn handle_incoming(
        &mut self,
        effects: &mut VecDeque<Effect>,
        frame: IncomingFrame,
    ) {
        match frame {
            IncomingFrame::Response(resp) => {
                self.handle_response(effects, resp)
            }
            IncomingFrame::Event(event) => self.handle_event(effects, event),
        }
    }

    fn handle_response(
        &mut self,
        effects: &mut VecDeque<Effect>,
        resp: CdpResponse,
    ) {
        let Some(pending) = self.pending.remove(&resp.id) else {
            effects.push_back(Effect::UnknownResponse(resp));
            return;
        };

        if let Some(err) = resp.error {
            effects.push_back(Effect::RequestFailed {
                id: resp.id,
                error: RequestFailure::Protocol(err),
            });
            return;
        }

        let result = resp.result.unwrap_or_else(|| json!({}));
        if let PendingKind::AttachTarget { target_id } = pending.kind
            && let Some(session_id) =
                result.get("sessionId").and_then(Value::as_str)
        {
            self.sessions.insert(target_id, session_id.to_string());
        }

        effects.push_back(Effect::Response {
            id: resp.id,
            result,
        });
    }

    fn handle_event(
        &mut self,
        effects: &mut VecDeque<Effect>,
        event: CdpEvent,
    ) {
        if event.method == "Target.detachedFromTarget" {
            let detached_session = event
                .params
                .get("sessionId")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let detached_target = event
                .params
                .get("targetId")
                .and_then(Value::as_str)
                .map(str::to_owned);

            if let Some(ref sid) = detached_session {
                self.sessions.retain(|_, cached_sid| cached_sid != sid);

                // Fail any pending requests scoped to the detached session.
                let orphaned: Vec<u64> = self
                    .pending
                    .iter()
                    .filter_map(|(id, req)| {
                        (req.session_id.as_deref() == Some(sid.as_str()))
                            .then_some(*id)
                    })
                    .collect();
                for id in orphaned {
                    self.pending.remove(&id);
                    effects.push_back(Effect::RequestFailed {
                        id,
                        error: RequestFailure::SessionDetached {
                            session_id: sid.clone(),
                        },
                    });
                }
            }

            if let Some(ref tid) = detached_target {
                self.sessions.remove(tid);
            }
        }

        effects.push_back(Effect::Event(event));
    }
}

#[state_machine(
    initial = "State::disconnected()",
    state(derive(Debug, Clone, Copy, PartialEq, Eq))
)]
impl CdpInner {
    #[state]
    fn disconnected(
        &mut self,
        context: &mut DispatchCtx<'_>,
        event: &Input,
    ) -> Outcome<State> {
        match event {
            Input::Connect => {
                context.connect_result = Some(Ok(()));
                Transition(State::connected())
            }
            Input::Disconnect => Handled,
            Input::Close => {
                self.sessions.clear();
                self.fail_all_pending(context.effects, || {
                    RequestFailure::Closed
                });
                context.effects.push_back(Effect::CloseTransport);
                Transition(State::closed())
            }
            Input::SendRequest => {
                context.send_result = Some(Err(MachineError::Disconnected));
                Handled
            }
            Input::AttachTarget => {
                context.attach_result = Some(Err(MachineError::Disconnected));
                Handled
            }
            Input::IncomingFrame => Handled,
        }
    }

    #[state]
    fn connected(
        &mut self,
        context: &mut DispatchCtx<'_>,
        event: &Input,
    ) -> Outcome<State> {
        match event {
            Input::Connect => {
                context.connect_result = Some(Ok(()));
                Handled
            }
            Input::Disconnect => {
                let reason = context
                    .reason
                    .take()
                    .unwrap_or_else(|| "transport disconnected".to_string());
                self.sessions.clear();
                self.fail_all_pending(context.effects, || {
                    RequestFailure::Disconnected {
                        reason: reason.clone(),
                    }
                });
                Transition(State::disconnected())
            }
            Input::Close => {
                self.sessions.clear();
                self.fail_all_pending(context.effects, || {
                    RequestFailure::Closed
                });
                context.effects.push_back(Effect::CloseTransport);
                Transition(State::closed())
            }
            Input::SendRequest => {
                let method =
                    context.method.take().expect("method set for SendRequest");
                let params = context.params.take();
                let session_id = context.session_id.take();
                let kind = if method == "Target.attachToTarget" {
                    params
                        .as_ref()
                        .and_then(|p| p.get("targetId"))
                        .and_then(Value::as_str)
                        .map(|tid| PendingKind::AttachTarget {
                            target_id: tid.to_string(),
                        })
                        .unwrap_or(PendingKind::Command)
                } else {
                    PendingKind::Command
                };
                let id = self.enqueue_request(
                    context.effects,
                    session_id,
                    method,
                    params,
                    kind,
                );
                context.send_result = Some(Ok(id));
                Handled
            }
            Input::AttachTarget => {
                let target_id = context
                    .target_id
                    .take()
                    .expect("target_id set for AttachTarget");
                if let Some(session_id) = self.sessions.get(&target_id) {
                    context.attach_result =
                        Some(Ok(AttachOutcome::Cached(session_id.clone())));
                } else {
                    let params = Some(json!({
                        "targetId": target_id,
                        "flatten": true,
                    }));
                    let id = self.enqueue_request(
                        context.effects,
                        None,
                        "Target.attachToTarget".to_string(),
                        params,
                        PendingKind::AttachTarget { target_id },
                    );
                    context.attach_result =
                        Some(Ok(AttachOutcome::Requested(id)));
                }
                Handled
            }
            Input::IncomingFrame => {
                if let Some(frame) = context.frame.take() {
                    self.handle_incoming(context.effects, frame);
                }
                Handled
            }
        }
    }

    #[state]
    fn closed(
        &mut self,
        context: &mut DispatchCtx<'_>,
        event: &Input,
    ) -> Outcome<State> {
        match event {
            Input::Connect => {
                context.connect_result = Some(Err(MachineError::Closed));
                Handled
            }
            Input::Disconnect | Input::Close | Input::IncomingFrame => Handled,
            Input::SendRequest => {
                context.send_result = Some(Err(MachineError::Closed));
                Handled
            }
            Input::AttachTarget => {
                context.attach_result = Some(Err(MachineError::Closed));
                Handled
            }
        }
    }
}

/// Sans-IO CDP protocol state machine.
pub struct CdpMachine {
    inner: StateMachine<CdpInner>,
    effects: VecDeque<Effect>,
}

impl std::fmt::Debug for CdpMachine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CdpMachine")
            .field("state", self.inner.state())
            .field("next_id", &self.inner.next_id)
            .field("pending", &self.inner.pending.len())
            .field("sessions", &self.inner.sessions.len())
            .field("effects", &self.effects.len())
            .finish()
    }
}

impl Default for CdpMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl CdpMachine {
    /// Creates a new CDP state machine in [`ConnectionState::Disconnected`].
    pub fn new() -> Self {
        Self {
            inner: CdpInner::default().state_machine(),
            effects: VecDeque::new(),
        }
    }

    /// Returns the current lifecycle state.
    pub fn state(&self) -> ConnectionState {
        match self.inner.state() {
            State::Disconnected {} => ConnectionState::Disconnected,
            State::Connected {} => ConnectionState::Connected,
            State::Closed {} => ConnectionState::Closed,
        }
    }

    /// Returns `true` when connected.
    pub fn is_connected(&self) -> bool {
        self.state() == ConnectionState::Connected
    }

    /// Returns `true` when permanently closed.
    pub fn is_closed(&self) -> bool {
        self.state() == ConnectionState::Closed
    }

    /// Returns the cached flat `sessionId` for `target_id`, if attached.
    pub fn session_for_target(&self, target_id: &str) -> Option<&str> {
        self.inner.sessions.get(target_id).map(String::as_str)
    }

    /// Number of currently cached target sessions.
    pub fn cached_session_count(&self) -> usize {
        self.inner.sessions.len()
    }

    /// Number of in-flight requests awaiting a response.
    pub fn pending_count(&self) -> usize {
        self.inner.pending.len()
    }

    /// Whether `id` is currently in flight.
    pub fn has_pending(&self, id: u64) -> bool {
        self.inner.pending.contains_key(&id)
    }

    /// Next request ID that will be assigned.
    pub fn next_request_id(&self) -> u64 {
        self.inner.next_id
    }

    /// Transitions `Disconnected -> Connected`. Idempotent if already connected.
    /// Fails with [`MachineError::Closed`] once closed.
    pub fn on_connect(&mut self) -> Result<(), MachineError> {
        let mut ctx = DispatchCtx::new(&mut self.effects);
        self.inner.handle_with_context(&Input::Connect, &mut ctx);
        ctx.connect_result.expect("Connect sets connect_result")
    }

    /// Transitions `Connected -> Disconnected`, clearing cached sessions and
    /// failing all in-flight requests with [`RequestFailure::Disconnected`].
    pub fn on_disconnect(&mut self, reason: impl Into<String>) {
        let mut ctx = DispatchCtx::new(&mut self.effects);
        ctx.reason = Some(reason.into());
        self.inner.handle_with_context(&Input::Disconnect, &mut ctx);
    }

    /// Permanently closes the machine, clearing cached sessions, failing all
    /// in-flight requests with [`RequestFailure::Closed`], and queueing
    /// [`Effect::CloseTransport`].
    pub fn close(&mut self) {
        let mut ctx = DispatchCtx::new(&mut self.effects);
        self.inner.handle_with_context(&Input::Close, &mut ctx);
    }

    /// Queues a CDP request when connected and returns its monotonic request ID.
    pub fn send_request(
        &mut self,
        session_id: Option<String>,
        method: impl Into<String>,
        params: Option<Value>,
    ) -> Result<u64, MachineError> {
        let mut ctx = DispatchCtx::new(&mut self.effects);
        ctx.method = Some(method.into());
        ctx.params = params;
        ctx.session_id = session_id;
        self.inner
            .handle_with_context(&Input::SendRequest, &mut ctx);
        ctx.send_result.expect("SendRequest sets send_result")
    }

    /// Attaches to `target_id` in flat mode, returning [`AttachOutcome::Cached`]
    /// if already attached or queueing `Target.attachToTarget` otherwise.
    pub fn attach_target(
        &mut self,
        target_id: impl Into<String>,
    ) -> Result<AttachOutcome, MachineError> {
        let mut ctx = DispatchCtx::new(&mut self.effects);
        ctx.target_id = Some(target_id.into());
        self.inner
            .handle_with_context(&Input::AttachTarget, &mut ctx);
        ctx.attach_result.expect("AttachTarget sets attach_result")
    }

    /// Processes a decoded incoming frame from the WebSocket transport.
    pub fn on_frame(&mut self, frame: IncomingFrame) {
        let mut ctx = DispatchCtx::new(&mut self.effects);
        ctx.frame = Some(frame);
        self.inner
            .handle_with_context(&Input::IncomingFrame, &mut ctx);
    }

    /// Pops the next pending outgoing effect, if any.
    pub fn pop_effect(&mut self) -> Option<Effect> {
        self.effects.pop_front()
    }

    /// Drains all queued outgoing effects in FIFO order.
    pub fn drain_effects(&mut self) -> Vec<Effect> {
        self.effects.drain(..).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use hegel::{TestCase, generators as gs};
    use serde_json::json;

    use super::*;

    #[test]
    fn send_before_connect_and_after_close_fails() {
        let mut m = CdpMachine::new();
        assert_eq!(m.state(), ConnectionState::Disconnected);
        assert_eq!(
            m.send_request(None, "Target.getTargets", None),
            Err(MachineError::Disconnected)
        );
        assert_eq!(m.attach_target("t1"), Err(MachineError::Disconnected));
        assert!(m.drain_effects().is_empty());

        m.on_connect().unwrap();
        assert_eq!(m.state(), ConnectionState::Connected);

        let id = m.send_request(None, "Target.getTargets", None).unwrap();
        assert_eq!(id, 1);
        assert_eq!(m.pending_count(), 1);
        let _ = m.drain_effects();

        m.close();
        assert_eq!(m.state(), ConnectionState::Closed);
        assert_eq!(m.pending_count(), 0);
        let effects = m.drain_effects();
        assert_eq!(
            effects,
            vec![
                Effect::RequestFailed {
                    id: 1,
                    error: RequestFailure::Closed,
                },
                Effect::CloseTransport,
            ]
        );

        // Post-close operations are rejected and emit no further effects.
        assert_eq!(m.on_connect(), Err(MachineError::Closed));
        assert_eq!(
            m.send_request(None, "Page.reload", None),
            Err(MachineError::Closed)
        );
        assert_eq!(m.attach_target("t1"), Err(MachineError::Closed));
        m.close();
        assert!(m.drain_effects().is_empty());
    }

    #[test]
    fn attach_caches_session_and_detached_event_evicts_and_fails_session_requests()
     {
        let mut m = CdpMachine::new();
        m.on_connect().unwrap();

        let AttachOutcome::Requested(attach_id) =
            m.attach_target("target-1").unwrap()
        else {
            panic!("expected Requested");
        };
        let effects = m.drain_effects();
        assert_eq!(
            effects,
            vec![Effect::SendFrame(CdpRequest::new(
                attach_id,
                "Target.attachToTarget",
                Some(json!({ "targetId": "target-1", "flatten": true })),
                None,
            ))]
        );

        m.on_frame(IncomingFrame::Response(CdpResponse {
            id: attach_id,
            result: Some(json!({ "sessionId": "sess-1" })),
            error: None,
            session_id: None,
        }));
        assert_eq!(m.session_for_target("target-1"), Some("sess-1"));
        let _ = m.drain_effects();

        // Second attach hits the cache with zero outgoing frames.
        assert_eq!(
            m.attach_target("target-1").unwrap(),
            AttachOutcome::Cached("sess-1".into())
        );
        assert!(m.drain_effects().is_empty());

        // Queue one session-scoped request and one browser-scoped request.
        let scoped_id = m
            .send_request(Some("sess-1".into()), "Page.reload", None)
            .unwrap();
        let root_id = m.send_request(None, "Target.getTargets", None).unwrap();
        let _ = m.drain_effects();

        // Detaching sess-1 evicts the cache and fails only the session-scoped request.
        let detach_event = CdpEvent {
            method: "Target.detachedFromTarget".into(),
            params: json!({ "sessionId": "sess-1" }),
            session_id: None,
        };
        m.on_frame(IncomingFrame::Event(detach_event.clone()));

        assert_eq!(m.session_for_target("target-1"), None);
        assert!(!m.has_pending(scoped_id));
        assert!(m.has_pending(root_id));
        assert_eq!(
            m.drain_effects(),
            vec![
                Effect::RequestFailed {
                    id: scoped_id,
                    error: RequestFailure::SessionDetached {
                        session_id: "sess-1".into(),
                    },
                },
                Effect::Event(detach_event),
            ]
        );
    }

    #[test]
    fn disconnect_fails_inflight_clears_cache_and_keeps_ids_monotonic() {
        let mut m = CdpMachine::new();
        m.on_connect().unwrap();

        let id1 = m.send_request(None, "Browser.getVersion", None).unwrap();
        let id2 = m.send_request(None, "Target.getTargets", None).unwrap();
        assert_eq!((id1, id2), (1, 2));
        let _ = m.drain_effects();

        m.on_disconnect("socket EOF");
        assert_eq!(m.state(), ConnectionState::Disconnected);
        assert_eq!(m.pending_count(), 0);
        assert_eq!(m.cached_session_count(), 0);
        assert_eq!(
            m.drain_effects(),
            vec![
                Effect::RequestFailed {
                    id: 1,
                    error: RequestFailure::Disconnected {
                        reason: "socket EOF".into(),
                    },
                },
                Effect::RequestFailed {
                    id: 2,
                    error: RequestFailure::Disconnected {
                        reason: "socket EOF".into(),
                    },
                },
            ]
        );

        // Reconnect preserves monotonic IDs so stale responses cannot collide.
        m.on_connect().unwrap();
        let id3 = m.send_request(None, "Target.getTargets", None).unwrap();
        assert_eq!(id3, 3);
        let _ = m.drain_effects();

        // Stale response for id1 is reported as UnknownResponse and does not disturb id3.
        let stale = CdpResponse {
            id: 1,
            result: Some(json!({})),
            error: None,
            session_id: None,
        };
        m.on_frame(IncomingFrame::Response(stale.clone()));
        assert_eq!(m.drain_effects(), vec![Effect::UnknownResponse(stale)]);
        assert!(m.has_pending(3));
    }

    #[test]
    fn out_of_order_responses_and_protocol_errors_resolve_independently() {
        let mut m = CdpMachine::new();
        m.on_connect().unwrap();

        let id1 = m.send_request(None, "A", None).unwrap();
        let id2 = m.send_request(None, "B", None).unwrap();
        let _ = m.drain_effects();

        // Respond to id2 first with an error, then id1 with a result.
        let err = CdpError {
            code: -32601,
            message: "Method not found".into(),
            data: None,
        };
        m.on_frame(IncomingFrame::Response(CdpResponse {
            id: id2,
            result: None,
            error: Some(err.clone()),
            session_id: None,
        }));
        m.on_frame(IncomingFrame::Response(CdpResponse {
            id: id1,
            result: Some(json!({ "ok": true })),
            error: None,
            session_id: None,
        }));

        assert_eq!(m.pending_count(), 0);
        assert_eq!(
            m.drain_effects(),
            vec![
                Effect::RequestFailed {
                    id: id2,
                    error: RequestFailure::Protocol(err),
                },
                Effect::Response {
                    id: id1,
                    result: json!({ "ok": true }),
                },
            ]
        );
    }

    /// Reference model for adversarial property-based state machine testing of [`CdpMachine`].
    struct MachineModel {
        machine: CdpMachine,
        state: ConnectionState,
        next_id: u64,
        /// Maps in-flight request ID -> (optional session_id, optional attach target_id).
        inflight: BTreeMap<u64, (Option<String>, Option<String>)>,
        /// Tracks every ID ever issued to verify strict monotonicity and no duplicates.
        issued: BTreeSet<u64>,
        /// Reference flat session cache: target_id -> session_id.
        sessions: BTreeMap<String, String>,
        session_seq: u64,
    }

    impl MachineModel {
        fn new() -> Self {
            Self {
                machine: CdpMachine::new(),
                state: ConnectionState::Disconnected,
                next_id: 1,
                inflight: BTreeMap::new(),
                issued: BTreeSet::new(),
                sessions: BTreeMap::new(),
                session_seq: 0,
            }
        }

        fn next_session_id(&mut self) -> String {
            self.session_seq += 1;
            format!("sess-{}", self.session_seq)
        }
    }

    #[hegel::state_machine]
    impl MachineModel {
        #[rule]
        fn connect(&mut self, _tc: TestCase) {
            let res = self.machine.on_connect();
            match self.state {
                ConnectionState::Disconnected => {
                    assert_eq!(res, Ok(()));
                    self.state = ConnectionState::Connected;
                }
                ConnectionState::Connected => {
                    assert_eq!(res, Ok(()));
                }
                ConnectionState::Closed => {
                    assert_eq!(res, Err(MachineError::Closed));
                }
            }
            assert!(self.machine.drain_effects().is_empty());
        }

        #[rule]
        fn send_command(&mut self, tc: TestCase) {
            let use_session = tc.draw(gs::booleans());
            let session_id = if use_session && !self.sessions.is_empty() {
                let vals: Vec<String> =
                    self.sessions.values().cloned().collect();
                let idx =
                    tc.draw(gs::integers::<usize>().max_value(vals.len() - 1));
                Some(vals[idx].clone())
            } else if use_session {
                Some(format!(
                    "sess-{}",
                    tc.draw(gs::integers::<u8>().max_value(4))
                ))
            } else {
                None
            };

            let res = self.machine.send_request(
                session_id.clone(),
                "Runtime.evaluate",
                Some(json!({})),
            );
            let effects = self.machine.drain_effects();

            match self.state {
                ConnectionState::Connected => {
                    let id = res.expect("connected send succeeds");
                    assert_eq!(id, self.next_id);
                    assert!(
                        self.issued.insert(id),
                        "duplicate request id {id}"
                    );
                    self.next_id += 1;
                    self.inflight.insert(id, (session_id.clone(), None));
                    assert_eq!(
                        effects,
                        vec![Effect::SendFrame(CdpRequest::new(
                            id,
                            "Runtime.evaluate",
                            Some(json!({})),
                            session_id,
                        ))]
                    );
                }
                ConnectionState::Disconnected => {
                    assert_eq!(res, Err(MachineError::Disconnected));
                    assert!(effects.is_empty());
                }
                ConnectionState::Closed => {
                    assert_eq!(res, Err(MachineError::Closed));
                    assert!(effects.is_empty());
                }
            }
        }

        #[rule]
        fn attach_target(&mut self, tc: TestCase) {
            let target_id =
                format!("t-{}", tc.draw(gs::integers::<u8>().max_value(3)));
            let res = self.machine.attach_target(target_id.clone());
            let effects = self.machine.drain_effects();

            match self.state {
                ConnectionState::Connected => {
                    if let Some(cached) = self.sessions.get(&target_id) {
                        assert_eq!(
                            res,
                            Ok(AttachOutcome::Cached(cached.clone()))
                        );
                        assert!(effects.is_empty());
                    } else {
                        let outcome = res.expect("connected attach succeeds");
                        let AttachOutcome::Requested(id) = outcome else {
                            panic!("expected Requested for uncached target");
                        };
                        assert_eq!(id, self.next_id);
                        assert!(
                            self.issued.insert(id),
                            "duplicate request id {id}"
                        );
                        self.next_id += 1;
                        self.inflight
                            .insert(id, (None, Some(target_id.clone())));
                        assert_eq!(effects.len(), 1);
                        assert!(
                            matches!(&effects[0], Effect::SendFrame(r) if r.id == id)
                        );
                    }
                }
                ConnectionState::Disconnected => {
                    assert_eq!(res, Err(MachineError::Disconnected));
                    assert!(effects.is_empty());
                }
                ConnectionState::Closed => {
                    assert_eq!(res, Err(MachineError::Closed));
                    assert!(effects.is_empty());
                }
            }
        }

        #[rule]
        fn receive_response(&mut self, tc: TestCase) {
            // Adversarially pick either an in-flight ID (possibly out-of-order) or an unknown ID.
            let pick_inflight =
                !self.inflight.is_empty() && tc.draw(gs::booleans());
            let id = if pick_inflight {
                let keys: Vec<u64> = self.inflight.keys().copied().collect();
                let idx =
                    tc.draw(gs::integers::<usize>().max_value(keys.len() - 1));
                keys[idx]
            } else {
                tc.draw(gs::integers::<u64>().max_value(self.next_id + 5))
            };
            let is_error = tc.draw(gs::booleans());
            let sid = self.next_session_id();

            let resp = if is_error {
                CdpResponse {
                    id,
                    result: None,
                    error: Some(CdpError {
                        code: -32000,
                        message: "boom".into(),
                        data: None,
                    }),
                    session_id: None,
                }
            } else {
                CdpResponse {
                    id,
                    result: Some(json!({ "sessionId": sid })),
                    error: None,
                    session_id: None,
                }
            };

            self.machine.on_frame(IncomingFrame::Response(resp.clone()));
            let effects = self.machine.drain_effects();

            if self.state != ConnectionState::Connected {
                assert!(effects.is_empty());
                return;
            }

            if let Some((_, attach_target)) = self.inflight.remove(&id) {
                if is_error {
                    assert_eq!(effects.len(), 1);
                    assert!(matches!(
                        &effects[0],
                        Effect::RequestFailed {
                            id: fid,
                            error: RequestFailure::Protocol(_),
                        } if *fid == id
                    ));
                } else {
                    if let Some(tid) = attach_target {
                        self.sessions.insert(tid, sid);
                    }
                    assert_eq!(effects.len(), 1);
                    assert!(
                        matches!(&effects[0], Effect::Response { id: rid, .. } if *rid == id)
                    );
                }
            } else {
                assert_eq!(effects, vec![Effect::UnknownResponse(resp)]);
            }
        }

        #[rule]
        fn detach_target_event(&mut self, tc: TestCase) {
            let sid = if !self.sessions.is_empty() && tc.draw(gs::booleans()) {
                let vals: Vec<String> =
                    self.sessions.values().cloned().collect();
                let idx =
                    tc.draw(gs::integers::<usize>().max_value(vals.len() - 1));
                vals[idx].clone()
            } else {
                format!("sess-{}", tc.draw(gs::integers::<u8>().max_value(5)))
            };

            let ev = CdpEvent {
                method: "Target.detachedFromTarget".into(),
                params: json!({ "sessionId": sid }),
                session_id: None,
            };
            self.machine.on_frame(IncomingFrame::Event(ev.clone()));
            let effects = self.machine.drain_effects();

            if self.state != ConnectionState::Connected {
                assert!(effects.is_empty());
                return;
            }

            self.sessions.retain(|_, v| v != &sid);
            let orphaned: Vec<u64> = self
                .inflight
                .iter()
                .filter_map(|(id, (req_sid, _))| {
                    (req_sid.as_deref() == Some(sid.as_str())).then_some(*id)
                })
                .collect();
            for id in &orphaned {
                self.inflight.remove(id);
            }

            let mut expected: Vec<Effect> = orphaned
                .into_iter()
                .map(|id| Effect::RequestFailed {
                    id,
                    error: RequestFailure::SessionDetached {
                        session_id: sid.clone(),
                    },
                })
                .collect();
            expected.push(Effect::Event(ev));
            assert_eq!(effects, expected);
        }

        #[rule]
        fn disconnect(&mut self, _tc: TestCase) {
            self.machine.on_disconnect("drop");
            let effects = self.machine.drain_effects();

            match self.state {
                ConnectionState::Connected => {
                    self.state = ConnectionState::Disconnected;
                    self.sessions.clear();
                    let expected: Vec<Effect> =
                        std::mem::take(&mut self.inflight)
                            .into_keys()
                            .map(|id| Effect::RequestFailed {
                                id,
                                error: RequestFailure::Disconnected {
                                    reason: "drop".into(),
                                },
                            })
                            .collect();
                    assert_eq!(effects, expected);
                }
                ConnectionState::Disconnected | ConnectionState::Closed => {
                    assert!(effects.is_empty());
                }
            }
        }

        #[rule]
        fn close(&mut self, _tc: TestCase) {
            self.machine.close();
            let effects = self.machine.drain_effects();

            match self.state {
                ConnectionState::Connected | ConnectionState::Disconnected => {
                    self.state = ConnectionState::Closed;
                    self.sessions.clear();
                    let mut expected: Vec<Effect> =
                        std::mem::take(&mut self.inflight)
                            .into_keys()
                            .map(|id| Effect::RequestFailed {
                                id,
                                error: RequestFailure::Closed,
                            })
                            .collect();
                    expected.push(Effect::CloseTransport);
                    assert_eq!(effects, expected);
                }
                ConnectionState::Closed => {
                    assert!(effects.is_empty());
                }
            }
        }

        #[invariant]
        fn matches_reference_model(&mut self, _tc: TestCase) {
            assert_eq!(self.machine.state(), self.state);
            assert_eq!(self.machine.next_request_id(), self.next_id);
            assert_eq!(self.machine.pending_count(), self.inflight.len());
            for id in self.inflight.keys() {
                assert!(self.machine.has_pending(*id));
            }
            assert_eq!(
                self.machine.cached_session_count(),
                self.sessions.len()
            );
            for (tid, sid) in &self.sessions {
                assert_eq!(
                    self.machine.session_for_target(tid),
                    Some(sid.as_str())
                );
            }
            if self.state != ConnectionState::Connected {
                assert_eq!(self.machine.pending_count(), 0);
                assert_eq!(self.machine.cached_session_count(), 0);
            }
        }
    }

    #[hegel::test(test_cases = 300)]
    fn cdp_machine_holds_invariants_under_adversarial_sequences(tc: TestCase) {
        hegel::stateful::machine(MachineModel::new())
            .steps(40)
            .run(tc);
    }
}
