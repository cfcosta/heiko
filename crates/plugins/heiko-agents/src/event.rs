//! The message an agent's events reach it as (ADR 0037): heiko's, not the
//! person's, one for every batch the coalescing window gathered.
//!
//! ```text
//! [events · 2 · 14:27:03–14:27:31]
//! - evening · schedule · evening:1791900000 · 14:27:03
//!   {"due":1791900000}
//! - triage · command · cmd:9f2c · 14:27:31
//!   {"args":"412","from":"heiko-agent"}
//! ```
//!
//! Each event is its trigger's name, its kind, its id, when it came, and
//! its data as JSON on the line under it. This text is for the model.
//! Agent authority comes exclusively from the original inbox entries.

use heiko_ai::message::{EventCard, EventInput, EventPreview};
use heiko_ui_plugin::agents::{Actor, AgentId, Hop};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The most of an event's data a message holds inline. The host keeps a
/// larger payload as a codemode artifact and puts its reference in the
/// line (ADR 0037); data it could not keep is cut here, and the line
/// says how much there was.
pub const INLINE_DATA: usize = 8 * 1024;

/// What fired an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Schedule,
    Command,
    Poll,
    Stream,
    Mcp,
    Message(Hop),
    /// A version of its `agent.luau` that did not load or whose tests
    /// failed: the agent hears so it can fix it.
    Version,
    /// The person's answer to one of its questions (`ask`).
    Answer(Option<Hop>),
    /// What it scheduled for itself from its conversation came due.
    Scheduled,
    /// A checkout started from this Inbox reached a terminal state.
    Change(Option<Hop>),
}

impl Kind {
    /// Only events produced by a declared rule update its last-run time.
    pub(crate) fn records_trigger(self) -> bool {
        match self {
            Self::Schedule
            | Self::Command
            | Self::Poll
            | Self::Stream
            | Self::Mcp
            | Self::Message(_) => true,
            Self::Version
            | Self::Answer(_)
            | Self::Scheduled
            | Self::Change(_) => false,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Schedule => "schedule",
            Kind::Command => "command",
            Kind::Poll => "poll",
            Kind::Stream => "stream",
            Kind::Mcp => "mcp",
            Kind::Message(_) => "message",
            Kind::Version => "version",
            Kind::Answer(_) => "answer",
            Kind::Scheduled => "scheduled",
            Kind::Change(_) => "change",
        }
    }
}

/// One event, as the agent's queue keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// The trigger that fired it, by its name in `triggers`.
    pub trigger: String,
    pub kind: Kind,
    /// Unique per trigger: a schedule's due time, a poll's key, a
    /// command's own. A repeat after a restart has the same one.
    pub id: String,
    /// When it came, in seconds since the epoch.
    pub at: i64,
    pub data: Value,
}

/// The events one turn hears, in the order they came.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    first: Event,
    rest: Vec<Event>,
}

impl From<Event> for Batch {
    fn from(first: Event) -> Self {
        Self {
            first,
            rest: Vec::new(),
        }
    }
}

impl Batch {
    pub fn gather(events: Vec<Event>) -> Option<Self> {
        let mut events = events.into_iter();
        Some(Self {
            first: events.next()?,
            rest: events.collect(),
        })
    }

    pub fn events(&self) -> impl Iterator<Item = &Event> {
        std::iter::once(&self.first).chain(&self.rest)
    }

    #[cfg(feature = "host")]
    pub(crate) fn events_mut(&mut self) -> impl Iterator<Item = &mut Event> {
        std::iter::once(&mut self.first).chain(&mut self.rest)
    }

    #[cfg(feature = "host")]
    pub(crate) fn return_to(self, waiting: &mut Vec<Event>) {
        *waiting = std::iter::once(self.first)
            .chain(self.rest)
            .chain(std::mem::take(waiting))
            .collect();
    }

    /// Every message contributes its depth even when a timer fires in
    /// the same window. Artifact references and clipped text cannot
    /// change which peer messages the agent heard.
    pub fn actor(&self, id: AgentId) -> Actor {
        let via = self
            .events()
            .filter_map(|event| match event.kind {
                Kind::Message(hop) => Some(hop),
                Kind::Change(via) | Kind::Answer(via) => via,
                _ => None,
            })
            .max();
        Actor { id, via }
    }

    #[cfg(feature = "host")]
    pub(crate) fn heard(&self) -> String {
        let mut names: Vec<_> =
            self.events().map(|event| event.trigger.as_str()).collect();
        names.dedup();
        match self.rest.len() {
            0 => format!("heard {}", self.first.trigger),
            n => format!("heard {} events: {}", 1 + n, names.join(", ")),
        }
    }

    /// The message the agent reads, its times at `utc_offset` seconds
    /// from UTC: the host's local time.
    pub fn input(&self, utc_offset: i32) -> EventInput {
        let at = |seconds: i64| clock(seconds, utc_offset);
        let (first, last) = self
            .rest
            .iter()
            .fold((self.first.at, self.first.at), |(min, max), event| {
                (min.min(event.at), max.max(event.at))
            });
        let (from, to) = (at(first), at(last));
        let span = if from == to {
            from
        } else {
            format!("{from}–{to}")
        };
        let count = self.rest.len() + 1;
        let mut text = format!("[events · {count} · {span}]");
        let mut events = Vec::new();
        for event in self.events() {
            let trigger = field(&event.trigger);
            let id = field(&event.id);
            let kind = event.kind.as_str();
            let time = at(event.at);
            let data = inline(&event.data);
            text.push_str(&format!(
                "\n- {trigger} · {kind} · {id} · {time}\n  {data}"
            ));
            if events.len() < 16 {
                events.push(EventPreview {
                    kind: kind.to_owned(),
                    trigger: preview(&trigger, 80),
                    id: preview(&id, 120),
                    time,
                    data_preview: if event.data.is_null() {
                        String::new()
                    } else {
                        preview(&data, 200)
                    },
                });
            }
        }
        let omitted = count - events.len();
        EventInput {
            text,
            card: EventCard {
                span,
                events,
                omitted,
            },
        }
    }
}

fn preview(text: &str, limit: usize) -> String {
    let mut chars = text.chars().filter(|ch| !ch.is_control());
    let mut value: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        value.push('…');
    }
    value
}

/// `seconds` since the epoch as `HH:MM:SS`, `utc_offset` seconds from
/// UTC.
pub fn clock(seconds: i64, utc_offset: i32) -> String {
    let of_day =
        (seconds.rem_euclid(86_400) + i64::from(utc_offset)).rem_euclid(86_400);
    format!(
        "{:02}:{:02}:{:02}",
        of_day / 3600,
        of_day % 3600 / 60,
        of_day % 60
    )
}

/// A name or an id as one field of an event's line: on one line, and
/// without the separator, even where its text meets the separators on
/// either side of it. Line breaks are spaces; each ` · ` is a space,
/// until none is left, a `·` at either end counting as one beside the
/// line's own.
fn field(text: &str) -> String {
    let mut padded = format!(" {} ", text.replace(['\n', '\r'], " "));
    while padded.contains(" · ") {
        padded = padded.replace(" · ", " ");
    }
    padded
        .get(1..padded.len() - 1)
        .unwrap_or_default()
        .to_owned()
}

/// `data` as compact JSON, cut at [`INLINE_DATA`] with a note of how
/// long it was.
fn inline(data: &Value) -> String {
    let json = data.to_string();
    if json.len() <= INLINE_DATA {
        return json;
    }
    let mut cut = INLINE_DATA;
    while !json.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{} … (cut: {} bytes in all)", &json[..cut], json.len())
}
