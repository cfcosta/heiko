//! The driver: one task that runs the [`Pool`] and its connection tasks,
//! routes server frames to lanes, and turns them into [`AssistantEvent`]s
//! for the runs.
//!
//! A connection carries one lane at a time, so a frame goes to the lane
//! the connection carries. Frames for a lane with no request in flight
//! are ignored.
//!
//! A refused upgrade reaches the caller immediately. The turn policy
//! decides if and when to try again, including for temporary refusals.
//! The account's latest refusal stays on the transport until success.
//!
//! Cancellation leaves the lane busy until the old response ends or
//! the socket closes. For a Lite response with a known id, try
//! `response.interrupt` and allow a bounded interval for the terminal.
//! A refusal or timeout closes the connection. Other cancellations
//! close it directly. A remote service may keep generating.
//!
//! Protocol recovery preserves the caller's single event stream. The
//! caller can inspect each attempt in [`crate::retry::AttemptBudget`]
//! or require explicit admission with [`crate::retry::AttemptBudget::observed`].
//!
//! Each response queue bounds pending events and payload bytes. A slow
//! consumer gets a terminal error without blocking the other lanes.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::Value;
use statig::blocking::{IntoStateMachineExt as _, StateMachine};
use tokio::{
    sync::{OwnedSemaphorePermit, mpsc, oneshot},
    time::Instant,
};

use self::request::{Effects, Input, Request};
use super::connection::{
    ConnectionEvent,
    ConnectionHandle,
    Connector,
    Outgoing,
    SocketError,
    SocketLimits,
    Sockets,
};
use crate::{
    event::{AssistantEvent, ErrorReason},
    message::{Timestamp, Usage},
    refusal::Refusal,
    responses::request::LITE_MARKER,
    retry::{
        AttemptBudget,
        Class,
        Delivery,
        Recovery,
        TransportKind,
        activity::Activity,
    },
    ws::proto::{
        continuation::Body,
        lane::Event,
        pool::{
            Affinity,
            ConnectionId,
            LaneId,
            Limits,
            Pool,
            PoolAction,
            PoolStats,
        },
    },
};

mod deadline;
mod queue;
mod request;

pub use queue::QueueLimits;
use queue::{Events, Inbox, Queues, Ticket};

/// How often the driver advances the pool's clock for rotation.
const TICK: Duration = Duration::from_secs(1);

/// Bound the wait for the interrupted response, even if it keeps streaming.
const INTERRUPT_GRACE: Duration = Duration::from_secs(5);

struct Interrupt {
    id: String,
    expires: Instant,
    /// The next request. Kept off the socket until the old response ends.
    pending: Option<Command>,
    _work: crate::retry::InFlight,
}

/// A handle on a running transport. Cloning shares the transport; it
/// stops when every handle and lane is dropped.
#[derive(Debug, Clone)]
pub struct Transport {
    commands: mpsc::Sender<Command>,
    queues: Arc<Queues>,
    /// The latest refusal, shared with the driver that records it.
    refusal: Arc<Mutex<Option<Refusal>>>,
}

/// A lane for one run. Dropping it closes the lane.
#[derive(Debug)]
pub struct LaneHandle {
    lane: LaneId,
    commands: mpsc::Sender<Command>,
    queues: Arc<Queues>,
    close: Option<mpsc::OwnedPermit<Command>>,
    _lease: OwnedSemaphorePermit,
}

/// The events of one request. Dropping it before the terminal event
/// cancels the request.
#[derive(Debug)]
pub struct Response {
    lane: LaneId,
    events: Inbox,
    cancel: Ticket,
    /// A rejected duplicate owns no upgrade refusal.
    pub(crate) attempt: Option<u32>,
}

/// A lane could not be admitted or the transport stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Stopped {
    #[error("the WebSocket transport stopped")]
    Closed,
    #[error("timed out waiting for WebSocket capacity")]
    AdmissionTimeout,
    #[error("WebSocket admission queue is full")]
    AdmissionFull,
    #[error("the ChatGPT plan cannot enforce an output token limit")]
    UnsupportedOutputLimit,
}

#[derive(Debug)]
enum Command {
    OpenLane {
        affinity: Affinity,
        eager: bool,
        owner: Transport,
        close: mpsc::OwnedPermit<Command>,
        lease: OwnedSemaphorePermit,
        reply: oneshot::Sender<LaneHandle>,
    },
    CloseLane(LaneId),
    Request {
        lane: LaneId,
        body: Body,
        model: String,
        timestamp: Timestamp,
        events: Events,
        activity: Activity,
    },
    /// Cancels the lane's request, if its caller dropped the response.
    Cancel(LaneId),
    Stats(oneshot::Sender<PoolStats>),
    CacheLapse(Arc<str>, oneshot::Sender<Option<CacheLapse>>),
}

/// When a conversation's prompt cache lapses: see
/// [`Transport::cache_lapse`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheLapse {
    /// When its connection last took a request.
    pub last_used: Instant,
    /// When its cache lapses.
    pub at: Instant,
}

impl Transport {
    /// Starts a transport on the current tokio runtime.
    pub fn start<C: Connector>(connector: C, limits: Limits) -> Self {
        Self::start_with_sockets(connector, limits, SocketLimits::default())
    }

    /// Like [`Self::start`] with explicit socket deadlines and capacity.
    pub fn start_with_sockets<C: Connector>(
        connector: C,
        limits: Limits,
        sockets: SocketLimits,
    ) -> Self {
        Self::start_with_limits(
            connector,
            limits,
            sockets,
            QueueLimits::default(),
        )
    }

    /// Starts a transport with explicit pool, socket and queue limits.
    pub fn start_with_limits<C: Connector>(
        connector: C,
        limits: Limits,
        sockets: SocketLimits,
        queues: QueueLimits,
    ) -> Self {
        let queues = Arc::new(Queues::new(queues));
        let (commands, receiver) =
            mpsc::channel(4 * queues.limits.max_lanes + 8);
        let (connection_events, connection_receiver) = mpsc::channel(32);
        let refusal = Arc::new(Mutex::new(None));
        let driver = Driver {
            refusal: refusal.clone(),
            connector: Arc::new(connector),
            pool: Pool::new(limits),
            connections: HashMap::new(),
            sockets: Sockets::new(sockets),
            connection_events,
            lanes: HashMap::new(),
            next_deadline: None,
            interrupting: HashMap::new(),
            origin: Instant::now(),
        };
        tokio::spawn(driver.run(receiver, connection_receiver));
        Self {
            commands,
            refusal,
            queues,
        }
    }

    /// The latest refusal, if no response has completed since: a refused
    /// connection, or a response that failed with a documented plan-usage
    /// code, such as a usage limit.
    pub fn refusal(&self) -> Option<Refusal> {
        self.refusal.lock().expect("not poisoned").clone()
    }

    pub(crate) fn retry_quota(&self) -> crate::retry::Quota {
        self.queues.quota.clone()
    }

    pub(crate) fn refusal_slot(&self) -> Arc<Mutex<Option<Refusal>>> {
        self.refusal.clone()
    }

    async fn ask<T>(
        &self,
        command: impl FnOnce(oneshot::Sender<T>) -> Command,
    ) -> Result<T, Stopped> {
        let (reply, answer) = oneshot::channel();
        self.commands
            .send(command(reply))
            .await
            .map_err(|_| Stopped::Closed)?;
        answer.await.map_err(|_| Stopped::Closed)
    }

    /// Opens a lane for a new run of `affinity`'s conversation.
    pub async fn open_lane(
        &self,
        affinity: Affinity,
    ) -> Result<LaneHandle, Stopped> {
        self.admit_lane(affinity, true).await
    }

    /// Reserve capacity now but defer the dial until the first request.
    /// An unused session will neither connect nor refresh a credential.
    pub async fn reserve_lane(
        &self,
        affinity: Affinity,
    ) -> Result<LaneHandle, Stopped> {
        self.admit_lane(affinity, false).await
    }

    async fn admit_lane(
        &self,
        affinity: Affinity,
        eager: bool,
    ) -> Result<LaneHandle, Stopped> {
        tokio::time::timeout(self.queues.limits.admission_timeout, async {
            let lease = self
                .queues
                .lanes
                .acquire()
                .await
                .ok_or(Stopped::AdmissionFull)?;
            let close = self
                .commands
                .clone()
                .reserve_owned()
                .await
                .map_err(|_| Stopped::Closed)?;
            self.ask(|reply| Command::OpenLane {
                affinity,
                eager,
                owner: self.clone(),
                close,
                lease,
                reply,
            })
            .await
        })
        .await
        .map_err(|_| Stopped::AdmissionTimeout)?
    }

    /// When the prompt cache of `path`'s conversation lapses, while it
    /// is idle: [`Pool::cache_lapse`]. `None` when no free connection
    /// serves it, or one of its lanes holds one.
    pub async fn cache_lapse(
        &self,
        path: &str,
    ) -> Result<Option<CacheLapse>, Stopped> {
        self.ask(|reply| Command::CacheLapse(path.into(), reply))
            .await
    }

    /// The pool's counters.
    pub async fn stats(&self) -> Result<PoolStats, Stopped> {
        self.ask(Command::Stats).await
    }
}

impl LaneHandle {
    /// Sends the lane's next request, given in full; the lane decides
    /// whether it goes out as a delta. `model` and `timestamp` label the
    /// response's events.
    ///
    /// A lane holds one request at a time: the previous response must
    /// have finished or been dropped.
    pub fn request(
        &self,
        body: Body,
        model: String,
        timestamp: Timestamp,
    ) -> Response {
        self.request_with(body, model, timestamp, &AttemptBudget::default())
    }

    /// Like [`Self::request`], with a budget shared with the retry loop.
    pub fn request_with(
        &self,
        body: Body,
        model: String,
        timestamp: Timestamp,
        budget: &AttemptBudget,
    ) -> Response {
        let slot = self.commands.clone().try_reserve_owned().ok();
        let admitted = slot.is_some();
        let cancel = Arc::new(Mutex::new(slot));
        let (events, receiver) = self.queues.channel(&cancel);
        let activity = Activity::claim(
            budget.clone(),
            TransportKind::WebSocket,
            &self.queues.quota,
        );
        let response = Response {
            lane: self.lane,
            attempt: activity.as_ref().ok().map(|claimed| claimed.number),
            events: receiver,
            cancel,
        };
        let activity = match activity {
            Ok(activity) => activity,
            Err(reason) => {
                events.reject(model, timestamp, reason);
                return response;
            }
        };
        let command = Command::Request {
            lane: self.lane,
            body,
            model,
            timestamp,
            events,
            activity,
        };
        if !admitted {
            command.reject("WebSocket transport is busy or stopped");
        } else if let Err(error) = self.commands.try_send(command) {
            error
                .into_inner()
                .reject("WebSocket transport is busy or stopped");
        }
        response
    }
}

impl Drop for LaneHandle {
    fn drop(&mut self) {
        if let Some(close) = self.close.take() {
            close.send(Command::CloseLane(self.lane));
        }
    }
}

impl Response {
    /// The next event. Reading it returns its byte credits to the queues.
    pub async fn next(&mut self) -> Option<AssistantEvent> {
        let event = self.events.recv().await?;
        if matches!(
            event,
            AssistantEvent::Done { .. } | AssistantEvent::Error { .. }
        ) {
            self.cancel.lock().expect("not poisoned").take();
        }
        Some(event)
    }
}

impl Drop for Response {
    fn drop(&mut self) {
        self.events.close();
        if let Some(ticket) = self.cancel.lock().expect("not poisoned").take() {
            ticket.send(Command::Cancel(self.lane));
        }
    }
}

struct Driver<C: Connector> {
    connector: Arc<C>,
    pool: Pool,
    connections: HashMap<ConnectionId, ConnectionHandle>,
    connection_events: mpsc::Sender<ConnectionEvent>,
    sockets: Sockets,
    /// The request in flight on each lane, until it is over.
    lanes: HashMap<LaneId, StateMachine<Request>>,
    next_deadline: Option<Instant>,
    /// A socket draining one cancelled response stays busy in the pool.
    interrupting: HashMap<ConnectionId, Interrupt>,
    origin: Instant,
    refusal: Arc<Mutex<Option<Refusal>>>,
}

impl<C: Connector> Driver<C> {
    async fn run(
        mut self,
        mut commands: mpsc::Receiver<Command>,
        mut connection_events: mpsc::Receiver<ConnectionEvent>,
    ) {
        let mut tick = tokio::time::interval(TICK);
        loop {
            tokio::select! {
                _ = deadline::wait(self.next_deadline), if self.next_deadline.is_some() => self.expire_due(),
                command = commands.recv() => match command {
                    Some(command) => {
                        self.expire_due();
                        self.command(command);
                    },
                    // Every handle is gone: stop, closing all connections.
                    None => return,
                },
                Some(event) = connection_events.recv() => {
                    self.expire_due();
                    self.connection_event(event);
                },
                _ = tick.tick() => {
                    self.expire_due();
                    let actions = self.pool.tick(self.origin.elapsed());
                    self.apply(actions);
                }
            }
        }
    }

    fn command(&mut self, command: Command) {
        if let Command::Request {
            lane,
            events,
            activity,
            ..
        } = &command
        {
            if events.is_closed() {
                return;
            }
            if let Some(at) = activity.budget.deadline() {
                if at <= Instant::now() {
                    command.reject(deadline::EXPIRED);
                    return;
                }
                deadline::schedule(&mut self.next_deadline, at);
            }
            if let Some(state) = self
                .pool
                .connection_of(*lane)
                .and_then(|id| self.interrupting.get_mut(&id))
            {
                if matches!(&state.pending, Some(Command::Request { events, .. }) if !events.is_closed())
                {
                    command.reject("a request is already waiting on this lane");
                } else {
                    state.pending = Some(command);
                }
                return;
            }
            if self.lanes.contains_key(lane) {
                command.reject("a request is already in progress on this lane");
                return;
            }
        }
        match command {
            Command::OpenLane {
                affinity,
                eager,
                owner,
                close,
                lease,
                reply,
            } => {
                if reply.is_closed() {
                    return;
                }
                let lane = if eager {
                    let (lane, actions) = self.pool.open_lane(affinity);
                    self.apply(actions);
                    lane
                } else {
                    self.pool.reserve_lane(affinity)
                };
                // Even cancellation after sending the reply drops a real
                // lane handle and closes the lane through its reserved slot.
                let _ = reply.send(LaneHandle {
                    lane,
                    commands: owner.commands,
                    queues: owner.queues,
                    close: Some(close),
                    _lease: lease,
                });
            }
            Command::CloseLane(lane) => {
                self.feed(lane, &Input::Failed(None));
                if let Some(state) = self
                    .pool
                    .connection_of(lane)
                    .and_then(|id| self.interrupting.remove(&id))
                    && let Some(pending) = state.pending
                {
                    pending
                        .reject("the lane closed before the request was sent");
                }
                if let Ok(actions) = self.pool.close_lane(lane) {
                    self.apply(actions);
                }
            }
            Command::Request {
                lane,
                body,
                model,
                timestamp,
                events,
                activity,
            } => {
                let lite = body
                    .fields
                    .get("client_metadata")
                    .and_then(|metadata| metadata.get(LITE_MARKER))
                    .is_some();
                self.lanes.insert(
                    lane,
                    Request::new(events, model, timestamp, lite, activity)
                        .state_machine(),
                );
                match self.pool.submit(lane, body) {
                    Ok(actions) => self.apply(actions),
                    Err(_) => {
                        self.feed(lane, &Input::Failed(None));
                    }
                }
            }
            Command::Cancel(lane) => {
                // A held request owns its prompt and budget but is not in
                // lanes yet. Drop it without waiting for the old interrupt.
                if let Some(state) = self
                    .pool
                    .connection_of(lane)
                    .and_then(|id| self.interrupting.get_mut(&id))
                    && matches!(&state.pending, Some(Command::Request { events, .. }) if events.is_closed())
                {
                    state.pending = None;
                    return;
                }
                // The lane's request now may be a later one than the
                // dropped response's.
                if !self
                    .lanes
                    .get(&lane)
                    .is_some_and(|request| request.inner().abandoned())
                {
                    return;
                }
                self.cut(lane, &Input::Cancel);
            }
            Command::Stats(reply) => {
                let _ = reply.send(self.pool.stats());
            }
            Command::CacheLapse(path, reply) => {
                let origin = self.origin;
                let _ = reply.send(self.pool.cache_lapse(&path).map(|lapse| {
                    CacheLapse {
                        last_used: origin + lapse.last_used,
                        at: origin + lapse.at,
                    }
                }));
            }
        }
    }

    fn cut(&mut self, lane: LaneId, input: &Input<'_>) {
        let Some(effects) = self.feed(lane, input) else {
            return;
        };
        // A Lite response with an id is stopped on the server;
        // any other goes with its connection.
        if let Some(cut) = effects.cut
            && let Some(id) = cut.interrupt
            && let Some(handle) = self.connections.get(&cut.on)
            && handle.send(Outgoing::Json(serde_json::json!({
                "type": "response.interrupt",
                "response_id": id,
                "mode": "discard_partial_items",
            })))
        {
            let expires = Instant::now() + INTERRUPT_GRACE;
            deadline::schedule(&mut self.next_deadline, expires);
            self.interrupting.insert(
                cut.on,
                Interrupt {
                    id,
                    expires,
                    pending: None,
                    _work: cut.work,
                },
            );
            return;
        }
        if let Ok(actions) = self.pool.cancel(lane) {
            self.apply(actions);
        }
    }

    fn connection_event(&mut self, event: ConnectionEvent) {
        match event {
            ConnectionEvent::Opened { connection } => {
                if let Some(handle) = self.connections.get_mut(&connection) {
                    handle.opened = true;
                }
            }
            ConnectionEvent::Closed {
                connection,
                refusal,
                retry_after,
                error,
            } => {
                let Some(handle) = self.connections.get(&connection) else {
                    return;
                };
                if let Some(refusal) = &refusal {
                    self.set_refusal(Some(refusal.clone()));
                }
                // The socket task always announces Opened before a write.
                // After that point even silence may mean the model ran.
                let refusal = refusal.or_else(|| {
                    (!handle.opened).then(|| {
                        Refusal::new(
                            Recovery::RetryLater,
                            None,
                            None,
                            None,
                            String::new(),
                            error.map_or_else(
                                || {
                                    "WebSocket connection failed before upgrade"
                                        .to_owned()
                                },
                                |error| error.to_string(),
                            ),
                        )
                    })
                });
                self.lose_connection(connection, refusal, retry_after, error);
            }
            ConnectionEvent::Frames { connection, frames } => {
                // The pool only creates requests on the default lane.
                // A named event cannot acknowledge a request, complete a
                // Lite interrupt or authorize work here. Preserve the
                // valid prefix, just as for a malformed WebSocket frame.
                if let Some(end) = frames
                    .iter()
                    .position(|(frame, _)| !frame["stream_id"].is_null())
                {
                    if end > 0 {
                        self.frames(connection, &frames[..end]);
                    }
                    self.lose_connection(
                        connection,
                        None,
                        None,
                        Some(SocketError::InvalidFrame),
                    );
                } else {
                    self.frames(connection, &frames);
                }
            }
        }
    }

    fn finish_interrupt(&mut self, connection: ConnectionId, reuse: bool) {
        let Some(state) = self.interrupting.remove(&connection) else {
            return;
        };
        if let Some(lane) = self.pool.lane_on(connection) {
            let result = if reuse {
                self.pool.interrupted(lane)
            } else {
                self.pool.cancel(lane)
            };
            if let Ok(actions) = result {
                self.apply(actions);
            }
        }
        if let Some(command) = state.pending {
            self.command(command);
        }
    }

    fn frames(&mut self, connection: ConnectionId, frames: &[(Value, usize)]) {
        if let Some(state) = self.interrupting.get(&connection) {
            for (frame, _) in frames {
                let kind = frame.get("type").and_then(Value::as_str);
                let response_id = frame
                    .get("response_id")
                    .or_else(|| frame.pointer("/response/id"))
                    .and_then(Value::as_str);
                if response_id.is_some_and(|id| id != state.id) {
                    continue;
                }
                match kind {
                    Some("response.interrupt.failed" | "error") => {
                        return self.finish_interrupt(connection, false);
                    }
                    Some(
                        "response.completed"
                        | "response.failed"
                        | "response.incomplete",
                    ) => {
                        return self.finish_interrupt(
                            connection,
                            response_id.is_some(),
                        );
                    }
                    _ => {}
                }
            }
            return;
        }
        let Some(lane) = self.pool.lane_on(connection) else {
            return;
        };
        let Some(effects) = self.feed(lane, &Input::Frames(frames)) else {
            return;
        };
        if let Some(refusal) = effects.refusal {
            self.set_refusal(Some(refusal));
        }
        if effects.abort {
            if let Ok(actions) = self.pool.cancel(lane) {
                self.apply(actions);
            }
        } else {
            if effects.progress {
                self.pool.activity(connection);
            }
            self.report(lane, effects.lane);
        }
    }

    /// Gives `input` to the request on `lane`, dropping it once it is
    /// over; `None` when the lane has none.
    fn feed(&mut self, lane: LaneId, input: &Input<'_>) -> Option<Effects> {
        let request = self.lanes.get_mut(&lane)?;
        let mut effects = Effects::default();
        request.handle_with_context(input, &mut effects);
        if matches!(request.state(), request::State::Over {}) {
            self.lanes.remove(&lane);
        }
        Some(effects)
    }

    /// Tells the pool what happened on `lane`, in order.
    fn report(&mut self, lane: LaneId, events: Vec<Event>) {
        for event in events {
            if matches!(event, Event::Completed { .. }) {
                self.set_refusal(None);
            }
            if let Ok(actions) = self.pool.handle(lane, event) {
                self.apply(actions);
            }
        }
    }

    fn set_refusal(&self, refusal: Option<Refusal>) {
        *self.refusal.lock().expect("not poisoned") = refusal;
    }

    fn lose_connection(
        &mut self,
        connection: ConnectionId,
        refusal: Option<Refusal>,
        retry_after: Option<Duration>,
        error: Option<SocketError>,
    ) {
        let interrupt = self.interrupting.remove(&connection);
        if self.connections.remove(&connection).is_some() {
            if let Some(refusal) = refusal
                && let Some(lane) = self.pool.lane_on(connection)
            {
                let generation = match error {
                    Some(SocketError::UnsupportedUpgrade { generation }) => {
                        Some(generation)
                    }
                    _ => None,
                };
                self.feed(
                    lane,
                    &Input::Refused(&refusal, retry_after, generation),
                );
            } else if let Some(error) = error
                && let Some(lane) = self.pool.lane_on(connection)
            {
                self.feed(lane, &Input::Failed(Some(error)));
            }
            let actions = self.pool.connection_lost(connection);
            self.apply(actions);
        }
        if let Some(command) = interrupt.and_then(|state| state.pending) {
            self.command(command);
        }
    }

    fn apply(&mut self, actions: Vec<PoolAction>) {
        let mut deferred = Vec::new();
        for action in actions {
            match action {
                PoolAction::Open(connection) => {
                    let handle = self.sockets.spawn(
                        connection,
                        self.connector.clone(),
                        self.connection_events.clone(),
                    );
                    self.connections.insert(connection, handle);
                }
                PoolAction::Close(connection) => {
                    self.connections.remove(&connection);
                    if let Some(state) = self.interrupting.remove(&connection)
                        && let Some(command) = state.pending
                    {
                        deferred.push(command);
                    }
                }
                PoolAction::Send {
                    connection,
                    lane,
                    body,
                } => {
                    if self.feed(lane, &Input::Sent(connection)).is_none() {
                        continue;
                    }
                    let Some(request) = self.lanes.get(&lane) else {
                        // The budget was exhausted before a held resend.
                        if let Ok(actions) = self.pool.cancel(lane) {
                            self.apply(actions);
                        }
                        continue;
                    };
                    if let Some(handle) = self.connections.get(&connection) {
                        if handle.full() {
                            self.lose_connection(
                                connection,
                                None,
                                None,
                                Some(SocketError::QueueFull),
                            );
                        } else {
                            let deadline = request.inner().deadline();
                            handle
                                .send_until(Outgoing::Request(body), deadline);
                        }
                    }
                }
                PoolAction::Fail { lane, .. } => {
                    self.feed(lane, &Input::Failed(None));
                }
            }
        }
        // Process the old lane's Fail action before publishing its successor.
        for command in deferred {
            self.command(command);
        }
    }
}

impl Command {
    fn reject(self, reason: &str) {
        if let Self::Request {
            events,
            model,
            timestamp,
            mut activity,
            ..
        } = self
        {
            activity.finish(|attempt| {
                attempt.queued_for = attempt.elapsed.unwrap_or_default();
                attempt.delivery = Delivery::Rejected;
                attempt.class = Some(Class::Fatal);
            });
            events.reject(model, timestamp, reason);
        }
    }
}

impl Events {
    fn reject(&self, model: String, timestamp: Timestamp, reason: &str) {
        self.send(AssistantEvent::Start {
            model,
            timestamp,
            response_id: None,
        });
        self.send(AssistantEvent::Error {
            reason: ErrorReason::Error,
            class: Class::Fatal,
            message: reason.to_owned(),
            usage: Usage::default(),
        });
    }
}
