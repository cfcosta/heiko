//! The streams agents keep open (ADR 0037): one task per stream that a
//! live version declares, which opens it, hands each frame to the
//! trigger's `parse`, queues what that gives, and opens it again when it
//! drops. The connection itself is `crate::stream`'s.

use super::*;
use crate::stream::{self, Connection, Frame, Read as Reading, Streamed};

/// How long `parse` may take on one frame.
const PARSE_LIMIT: Duration = Duration::from_secs(2);

/// The streams `read`'s live version declares, by trigger.
pub(super) fn declared(read: &Read) -> Vec<(String, TriggerKind)> {
    watchers::declared(read, |k| matches!(k, TriggerKind::Stream { .. }))
}

impl Agents {
    /// The same agents, their streams waiting from `first` to `longest`
    /// to open again. Before it is shared.
    pub fn with_stream_waits(
        mut self,
        first: Duration,
        longest: Duration,
    ) -> Self {
        Arc::get_mut(&mut self.0)
            .expect("set before the agents are shared")
            .streams
            .waits = (first, longest);
        self
    }

    /// Closes every stream, as heiko does when it goes.
    pub async fn close_streams(&self) {
        self.0.streams.close();
    }

    /// Keeps a stream open for each one `declared` names, by agent, and
    /// only those: one removed or changed closes, one new opens. Whether
    /// anything changed.
    pub(super) async fn keep_streams(
        &self,
        declared: Vec<(String, Vec<(String, TriggerKind)>)>,
    ) -> bool {
        self.keep_triggers(
            &self.0.streams,
            declared,
            |kept| &mut kept.streams,
            |s| &s.kind,
            Streamed::new,
            |agents, agent, trigger, kind, cancel| async move {
                agents.run_stream(&agent, &trigger, &kind, &cancel).await;
            },
        )
        .await
    }

    /// Keeps `agent`'s stream `trigger` open until `cancel`: opens it,
    /// reads it, and opens it again when it drops.
    async fn run_stream(
        &self,
        agent: &str,
        trigger: &str,
        kind: &TriggerKind,
        cancel: &CancellationToken,
    ) {
        let key = (agent.to_owned(), trigger.to_owned());
        let (first, longest) = self.0.streams.waits;
        let mut failures = 0;
        // How long the server asked to wait, the last time it said.
        let mut retry = None;
        loop {
            let read = tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                read = self.read_stream(agent, trigger, kind, &mut failures, &mut retry) => read,
            };
            self.0.streams.mark_closed(&key);
            if let Err(error) = read {
                failures += 1;
                eprintln!("{NAME}: {agent}'s stream {trigger}: {error}");
                self.0
                    .store
                    .update(agent, |kept| {
                        if let Some(streamed) = kept.streams.get_mut(trigger)
                            && streamed.kind == *kind
                        {
                            streamed.error = Some(error);
                        }
                    })
                    .await
                    .unwrap_or_else(|e| eprintln!("{NAME}: {agent}: {e:#}"));
            }
            self.0.env.refresh();
            // The server's `retry:` is the least it waits, within the
            // longest wait.
            let wait = stream::backoff(failures, first, longest, retry);
            tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                () = tokio::time::sleep(wait) => {}
            }
        }
        self.0.streams.mark_closed(&key);
        self.0.env.refresh();
    }

    /// Opens `agent`'s stream `trigger` once and reads it to its end:
    /// `Ok` when the server closed it, else why it failed, scrubbed of
    /// every secret. Once it opens, `failures` starts over; `retry` takes
    /// what the server says of how long to wait.
    async fn read_stream(
        &self,
        agent: &str,
        trigger: &str,
        kind: &TriggerKind,
        failures: &mut u32,
        retry: &mut Option<Duration>,
    ) -> Result<(), String> {
        let secrets = self
            .0
            .env
            .secrets(agent)
            .read()
            .await
            .map_err(|error| format!("heiko's secret store: {error}"))?;
        let scrub = heiko_net::secrets::Scrub::new(&secrets);
        let last_id = self
            .0
            .store
            .read(agent, |kept| {
                kept.streams
                    .get(trigger)
                    .and_then(|streamed| streamed.last_id.clone())
            })
            .await
            .map_err(|e| format!("{e:#}"))?;
        let mut connection = Connection::open(kind, &secrets, last_id)
            .await
            .map_err(|error| scrub.text(&error))?;
        *failures = 0;
        self.0
            .streams
            .mark_open((agent.to_owned(), trigger.to_owned()));
        self.0
            .store
            .update(agent, |kept| {
                if let Some(streamed) = kept.streams.get_mut(trigger) {
                    streamed.error = None;
                }
            })
            .await
            .map_err(|e| format!("{e:#}"))?;
        self.0.env.refresh();
        while let Some(read) = connection.next().await {
            if let Some(asked) = connection.retry() {
                *retry = Some(asked);
            }
            match read.map_err(|error| scrub.text(&error))? {
                Reading::TooLarge => eprintln!(
                    "{NAME}: {agent}'s stream {trigger}: a frame longer than \
                     {} KiB was dropped",
                    stream::MAX_FRAME / 1024
                ),
                Reading::Frame(frame) => {
                    let frame = Frame {
                        value: scrub.value(&frame.value),
                        id: frame.id,
                    };
                    self.take_frame(agent, trigger, kind, frame).await?;
                }
            }
        }
        Ok(())
    }

    /// Hands `frame` to `trigger`'s `parse`, keeps the state it leaves,
    /// and queues the event it gives unless that event fired lately. A
    /// `parse` that fails says why on the agent's page; the stream goes
    /// on.
    async fn take_frame(
        &self,
        agent: &str,
        trigger: &str,
        kind: &TriggerKind,
        frame: Frame,
    ) -> Result<(), String> {
        let state = self
            .0
            .store
            .read(agent, |kept| {
                kept.streams
                    .get(trigger)
                    .map(|streamed| streamed.state.clone())
            })
            .await
            .map_err(|e| format!("{e:#}"))?
            .unwrap_or_else(|| json!({}));
        let parsed =
            self.parse_frame(agent, trigger, &frame.value, &state).await;
        if let Err(error) = &parsed {
            eprintln!("{NAME}: {agent}'s stream {trigger}: {error}");
        }
        let now = self.0.clock.now();
        self.0
            .store
            .frame(agent, |kept| {
                let Some(streamed) = kept.streams.get_mut(trigger) else {
                    return;
                };
                // It changed while it read: the new one starts afresh.
                if streamed.kind != *kind {
                    return;
                }
                if frame.id.is_some() {
                    streamed.last_id.clone_from(&frame.id);
                }
                let event = match parsed {
                    Ok((event, state)) => {
                        streamed.state = state;
                        streamed.error = None;
                        event.filter(|(id, _)| streamed.fresh(id))
                    }
                    Err(error) => {
                        streamed.error =
                            Some(format!("`parse` failed: {error}"));
                        None
                    }
                };
                if let Some((id, data)) = event {
                    kept.enqueue(Event {
                        trigger: trigger.to_owned(),
                        kind: Kind::Stream,
                        id,
                        at: now,
                        data,
                    });
                }
            })
            .await
            .map_err(|e| format!("{e:#}"))?;
        self.0.env.refresh();
        Ok(())
    }

    /// What `agent`'s live version's `parse` makes of `frame` for the
    /// stream `trigger`, given its `state`: the event, if any, as its id
    /// and data, and the state it leaves.
    async fn parse_frame(
        &self,
        agent: &str,
        trigger: &str,
        frame: &Value,
        state: &Value,
    ) -> Result<(Option<(String, Value)>, Value), String> {
        let live = self
            .0
            .registry
            .live(agent)
            .await
            .ok_or("no version of it is live")?;
        let (frame, state) = (frame.to_string(), state.to_string());
        if state.len() > heiko_net::http::MAX_JSON_BYTES {
            return Err("its state is longer than a stream keeps".into());
        }
        let script = format!(
            "local heiko = require(\"heiko\")\n\
             return heiko._parse_frame(require(\"agent\"), {trigger}, \
             json.decode({frame}), json.decode({state}))\n",
            trigger = long_string(trigger),
            frame = long_string(&frame),
            state = long_string(&state),
        );
        let parsed = live
            .package
            .evaluate(agent, script, PARSE_LIMIT, CancellationToken::new())
            .await?;
        let state = parsed.get("state").cloned().unwrap_or_else(|| json!({}));
        let event = match parsed.get("event") {
            None | Some(Value::Null) => None,
            Some(event) => Some((
                event
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("an event from `parse` has no id")?
                    .to_owned(),
                event.get("data").cloned().unwrap_or(Value::Null),
            )),
        };
        Ok((event, state))
    }
}
