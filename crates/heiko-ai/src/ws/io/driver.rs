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
//! A cancelled request that was already sent keeps streaming on the
//! server, and the server answers a connection's requests in order, so
//! the next request there would wait for its tail. A Responses Lite
//! request whose response id is known is stopped on the server instead:
//! the driver sends `response.interrupt` (Codex's instant interrupt), the
//! tail ends within milliseconds, and the lane keeps its connection and
//! the cache it holds. If the server refuses
//! (`response.interrupt.failed`: a model that does not support it), or
//! the request was not Lite or had no id yet, the connection closes,
//! which stops the response. Keep the lane busy until its old response
//! ends or the socket closes. This way no request sent behind the
//! interrupt needs to be replayed on a refusal.
//!
//! Recoveries are invisible to the caller
//! (`docs/reference/openai-websocket.md`, "Retries are invisible to the
//! caller"): when a lane resends a request, the error that caused it is
//! not forwarded, and the resent attempt's `Start` is dropped, so the
//! caller sees exactly one `Start` and no `Error`. An `Error` reaches the
//! caller only when the lane gives up.
//!
//! Events go to each caller over an unbounded channel, so a slow caller
//! never holds up another lane; backpressure within a run is the agent
//! loop's job.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::Value;
use statig::blocking::{IntoStateMachineExt as _, StateMachine};
use tokio::{
    sync::{mpsc, oneshot},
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
    retry::{AttemptBudget, Class, Recovery, TransportKind},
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

mod request;

/// How often the driver advances the pool's clock for rotation.
const TICK: Duration = Duration::from_secs(1);

/// Bound the wait for the interrupted response, even if it keeps streaming.
const INTERRUPT_GRACE: Duration = Duration::from_secs(5);

struct Interrupt {
    id: String,
    started: Instant,
    /// The next request. Kept off the socket until the old response ends.
    pending: Option<Command>,
}

/// A handle on a running transport. Cloning shares the transport; it
/// stops when every handle and lane is dropped.
#[derive(Debug, Clone)]
pub struct Transport {
    commands: mpsc::UnboundedSender<Command>,
    /// The latest refusal, shared with the driver that records it.
    refusal: Arc<Mutex<Option<Refusal>>>,
}

/// A lane for one run. Dropping it closes the lane.
#[derive(Debug)]
pub struct LaneHandle {
    lane: LaneId,
    commands: mpsc::UnboundedSender<Command>,
}

/// The events of one request. Dropping it before the terminal event
/// cancels the request.
#[derive(Debug)]
pub struct Response {
    lane: LaneId,
    events: mpsc::UnboundedReceiver<AssistantEvent>,
    commands: mpsc::UnboundedSender<Command>,
    finished: bool,
}

/// The transport stopped before answering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the WebSocket transport stopped")]
pub struct Stopped;

#[derive(Debug)]
enum Command {
    OpenLane(Affinity, oneshot::Sender<LaneId>),
    CloseLane(LaneId),
    Request {
        lane: LaneId,
        body: Body,
        model: String,
        timestamp: Timestamp,
        events: mpsc::UnboundedSender<AssistantEvent>,
        budget: AttemptBudget,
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
        let (commands, receiver) = mpsc::unbounded_channel();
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
            interrupting: HashMap::new(),
            origin: Instant::now(),
        };
        tokio::spawn(driver.run(receiver, connection_receiver));
        Self { commands, refusal }
    }

    /// The latest refusal, if no response has completed since: a refused
    /// connection, or a response that failed with a documented plan-usage
    /// code, such as a usage limit.
    pub fn refusal(&self) -> Option<Refusal> {
        self.refusal.lock().expect("not poisoned").clone()
    }

    async fn ask<T>(
        &self,
        command: impl FnOnce(oneshot::Sender<T>) -> Command,
    ) -> Result<T, Stopped> {
        let (reply, answer) = oneshot::channel();
        self.commands.send(command(reply)).map_err(|_| Stopped)?;
        answer.await.map_err(|_| Stopped)
    }

    /// Opens a lane for a new run of `affinity`'s conversation.
    pub async fn open_lane(
        &self,
        affinity: Affinity,
    ) -> Result<LaneHandle, Stopped> {
        let lane = self.ask(|reply| Command::OpenLane(affinity, reply)).await?;
        Ok(LaneHandle {
            lane,
            commands: self.commands.clone(),
        })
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
        budget.current(|attempt| {
            attempt.transport = Some(TransportKind::WebSocket)
        });
        let (events, receiver) = mpsc::unbounded_channel();
        let _ = self.commands.send(Command::Request {
            lane: self.lane,
            body,
            model,
            timestamp,
            events,
            budget: budget.clone(),
        });
        Response {
            lane: self.lane,
            events: receiver,
            commands: self.commands.clone(),
            finished: false,
        }
    }
}

impl Drop for LaneHandle {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::CloseLane(self.lane));
    }
}

impl Response {
    /// The next event; `None` after the terminal event.
    pub async fn next(&mut self) -> Option<AssistantEvent> {
        let event = self.events.recv().await;
        if matches!(
            event,
            Some(AssistantEvent::Done { .. } | AssistantEvent::Error { .. })
                | None
        ) {
            self.finished = true;
        }
        event
    }
}

impl Drop for Response {
    /// Cancels the request, unless it finished. Closed first, so the
    /// driver tells it from the lane's next request, which a response
    /// whose `Done` it never read may outlive.
    fn drop(&mut self) {
        self.events.close();
        if !self.finished {
            let _ = self.commands.send(Command::Cancel(self.lane));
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
    /// A socket draining one cancelled response stays busy in the pool.
    interrupting: HashMap<ConnectionId, Interrupt>,
    origin: Instant,
    refusal: Arc<Mutex<Option<Refusal>>>,
}

impl<C: Connector> Driver<C> {
    async fn run(
        mut self,
        mut commands: mpsc::UnboundedReceiver<Command>,
        mut connection_events: mpsc::Receiver<ConnectionEvent>,
    ) {
        let mut tick = tokio::time::interval(TICK);
        loop {
            tokio::select! {
                command = commands.recv() => match command {
                    Some(command) => self.command(command),
                    // Every handle is gone: stop, closing all connections.
                    None => return,
                },
                Some(event) = connection_events.recv() => self.connection_event(event),
                _ = tick.tick() => {
                    let expired: Vec<_> = self.interrupting.iter()
                        .filter_map(|(id, state)| (state.started.elapsed() >= INTERRUPT_GRACE).then_some(*id))
                        .collect();
                    for id in expired {
                        self.finish_interrupt(id, false);
                    }
                    let actions = self.pool.tick(self.origin.elapsed());
                    self.apply(actions);
                }
            }
        }
    }

    fn command(&mut self, command: Command) {
        if let Command::Request { lane, events, .. } = &command {
            if events.is_closed() {
                return;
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
            Command::OpenLane(affinity, reply) => {
                let (lane, actions) = self.pool.open_lane(affinity);
                self.apply(actions);
                if reply.send(lane).is_err() {
                    self.command(Command::CloseLane(lane));
                }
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
                budget,
            } => {
                let lite = body
                    .fields
                    .get("client_metadata")
                    .and_then(|metadata| metadata.get(LITE_MARKER))
                    .is_some();
                self.lanes.insert(
                    lane,
                    Request::new(events, model, timestamp, lite, budget)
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
                // The lane's request now may be a later one than the
                // dropped response's.
                if !self
                    .lanes
                    .get(&lane)
                    .is_some_and(|request| request.inner().abandoned())
                {
                    return;
                }
                let Some(effects) = self.feed(lane, &Input::Cancel) else {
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
                    self.interrupting.insert(
                        cut.on,
                        Interrupt {
                            id,
                            started: Instant::now(),
                            pending: None,
                        },
                    );
                    return;
                }
                if let Ok(actions) = self.pool.cancel(lane) {
                    self.apply(actions);
                }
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
            ConnectionEvent::Frame {
                connection, frame, ..
            } => {
                // Frames still queued from a connection the pool closed
                // (a stalled one) belong to requests resent elsewhere.
                if self.connections.contains_key(&connection) {
                    self.pool.activity(connection);
                    self.frame(connection, &frame);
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

    fn frame(&mut self, connection: ConnectionId, frame: &Value) {
        let kind = frame.get("type").and_then(Value::as_str);
        if let Some(state) = self.interrupting.get(&connection) {
            let response_id = frame
                .get("response_id")
                .or_else(|| frame.pointer("/response/id"))
                .and_then(Value::as_str);
            if response_id.is_some_and(|id| id != state.id) {
                return;
            }
            match kind {
                Some("response.interrupt.failed" | "error") => {
                    self.finish_interrupt(connection, false)
                }
                Some(
                    "response.completed"
                    | "response.failed"
                    | "response.incomplete",
                ) => {
                    self.finish_interrupt(connection, response_id.is_some());
                }
                _ => {}
            }
            return;
        }
        if matches!(
            kind,
            Some("response.interrupt.accepted" | "response.interrupt.failed")
        ) {
            // A late reply to an interrupt whose response already ended.
            return;
        }
        if let Some(refusal) = Refusal::from_frame(frame) {
            self.set_refusal(Some(refusal));
        }
        let Some(lane) = self.pool.lane_on(connection) else {
            return;
        };
        let Some(effects) = self.feed(lane, &Input::Frame(frame)) else {
            return;
        };
        self.report(lane, effects.lane);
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
                self.feed(lane, &Input::Refused(&refusal, retry_after));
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
                    if !self.lanes.contains_key(&lane) {
                        // The budget was exhausted before a held resend.
                        if let Ok(actions) = self.pool.cancel(lane) {
                            self.apply(actions);
                        }
                    } else if let Some(handle) =
                        self.connections.get(&connection)
                    {
                        if handle.full() {
                            self.lose_connection(
                                connection,
                                None,
                                None,
                                Some(SocketError::QueueFull),
                            );
                        } else {
                            handle.send(Outgoing::Request(body));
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
            ..
        } = self
        {
            let _ = events.send(AssistantEvent::Start {
                model,
                timestamp,
                response_id: None,
            });
            let _ = events.send(AssistantEvent::Error {
                reason: ErrorReason::Error,
                class: Class::Fatal,
                message: reason.to_owned(),
                usage: Usage::default(),
            });
        }
    }
}
