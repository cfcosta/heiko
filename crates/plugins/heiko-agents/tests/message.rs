use heiko_agents::event::Kind;
use heiko_ui_plugin::agents::Hop;

pub fn kinds() -> [Kind; 8] {
    [
        Kind::Schedule,
        Kind::Command,
        Kind::Poll,
        Kind::Mcp,
        Kind::Message(Hop::FIRST),
        Kind::Answer(None),
        Kind::Scheduled,
        Kind::Change {
            inbox: heiko_agent::tool::RunId("inbox".into()),
            via: None,
        },
    ]
}

/// For short batches, pair the actual card with the full data delivered
/// to the model. Receipts never carry the model payload.
pub fn events(
    input: &heiko_ai::message::EventInput,
) -> impl Iterator<Item = (&heiko_ai::message::EventPreview, &str)> {
    assert_eq!(input.card.omitted, 0);
    let mut lines = input.text.lines();
    let count = input.card.events.len();
    assert_eq!(
        lines.next().unwrap(),
        format!("[events · {count} · {}]", input.card.span)
    );
    assert_eq!(lines.clone().count(), 2 * count);
    input.card.events.iter().map(move |event| {
        assert_eq!(
            lines.next().unwrap(),
            format!(
                "- {} · {} · {} · {}",
                event.trigger,
                event.kind.as_str(),
                event.id,
                event.time
            )
        );
        (event, lines.next().unwrap().strip_prefix("  ").unwrap())
    })
}
