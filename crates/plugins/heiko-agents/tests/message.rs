use heiko_agents::event::Kind;
use heiko_ui_plugin::agents::Hop;

pub const KINDS: [Kind; 10] = [
    Kind::Schedule,
    Kind::Command,
    Kind::Poll,
    Kind::Stream,
    Kind::Mcp,
    Kind::Message(Hop::FIRST),
    Kind::Version,
    Kind::Answer(None),
    Kind::Scheduled,
    Kind::Change(None),
];

/// Read the text sent to the model independently of the host renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// The times it spans, as the header says them.
    pub span: String,
    pub events: Vec<Shown>,
}

/// One event of a [`Message`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub trigger: String,
    pub kind: &'static str,
    pub id: String,
    /// When it came, `HH:MM:SS`.
    pub time: String,
    /// Its data, as the message holds it: JSON, or JSON cut short.
    pub data: String,
}

impl Message {
    /// `text` as an event message, if it is one: heiko writes them, so
    /// one the person typed that only looks like one still reads as
    /// one, and draws as a card.
    pub fn parse(text: &str) -> Option<Message> {
        let mut lines = text.lines();
        let header = lines
            .next()?
            .strip_prefix("[events · ")?
            .strip_suffix(']')?;
        let (count, span) = header.split_once(" · ")?;
        let count: usize = count.parse().ok()?;
        let mut events = Vec::new();
        while let Some(line) = lines.next() {
            let fields: Vec<&str> =
                line.strip_prefix("- ")?.split(" · ").collect();
            let [trigger, kind, id, time] = fields[..] else {
                return None;
            };
            let data = lines.next()?.strip_prefix("  ")?;
            events.push(Shown {
                trigger: trigger.to_owned(),
                kind: KINDS
                    .iter()
                    .map(|k| k.as_str())
                    .find(|name| *name == kind)?,
                id: id.to_owned(),
                time: time.to_owned(),
                data: data.to_owned(),
            });
        }
        (events.len() == count).then(|| Message {
            span: span.to_owned(),
            events,
        })
    }
}
