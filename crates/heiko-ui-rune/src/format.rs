//! Re-exports toolkit-free formatting helpers from [`heiko_ui_shell::format`]
//! plus `RuneShellState` convenience wrappers.

pub(crate) use heiko_ui_shell::format::{
    format_retry_label,
    format_stop_notice,
    format_tokens,
};

use crate::state::{RuneShellState, ShellLayout};

/// Maximum number of individual event summaries included in a single-line
/// event batch summary (e.g. inspector event log).
const MAX_INLINE_EVENT_SUMMARIES: usize = 3;

/// Formats one [`heiko_ai::message::EventPreview`] into a concise,
/// human-readable description of what happened.
pub(crate) fn format_event_preview(
    event: &heiko_ai::message::EventPreview,
) -> String {
    use heiko_ai::message::EventKind;
    let label = match event.kind {
        EventKind::Schedule => "Scheduled check",
        EventKind::Command => "Command",
        EventKind::Poll => "Update",
        EventKind::Mcp => "Connected tool",
        EventKind::Scheduled => "Reminder",
        EventKind::App => "Chat of the app",
        EventKind::Answer => return "Your reply".to_owned(),
        EventKind::Change => return "Change finished".to_owned(),
        EventKind::Message => return "Message from a teammate".to_owned(),
    };
    let trigger = event.trigger.trim();
    if trigger.is_empty() {
        label.to_owned()
    } else {
        format!("{label} · {trigger}")
    }
}

/// Headline for an [`heiko_ai::message::EventCard`] timeline row: shows the
/// actual event summary when there is a single event, or the counted batch
/// label (`"3 events"`) when there are multiple or omitted events.
pub(crate) fn format_event_card_headline(
    card: &heiko_ai::message::EventCard,
) -> String {
    if card.events.len() == 1 && card.omitted == 0 {
        format_event_preview(&card.events[0])
    } else {
        heiko_ui_data::format::counted(card.count(), "event")
    }
}

/// Single-line summary of an [`heiko_ai::message::EventCard`] for compact lists
/// such as the inspector event log.
pub(crate) fn format_event_card_summary(
    card: &heiko_ai::message::EventCard,
) -> String {
    if card.events.len() == 1 && card.omitted == 0 {
        return format_event_preview(&card.events[0]);
    }
    let count = heiko_ui_data::format::counted(card.count(), "event");
    if card.events.is_empty() {
        return count;
    }
    let shown = card.events.len().min(MAX_INLINE_EVENT_SUMMARIES);
    let mut parts: Vec<String> = card.events[..shown]
        .iter()
        .map(format_event_preview)
        .collect();
    let remaining = card.count().saturating_sub(shown);
    if remaining > 0 {
        parts.push(format!("+ {remaining} more"));
    }
    format!("{count}: {}", parts.join(", "))
}

/// What a session has beside its thing: `SESSION` in `layout.luau`, less
/// its padding.
const SESSION_BESIDE: f32 = 392.0;

pub(crate) fn content_width(s: &RuneShellState, layout: ShellLayout) -> f32 {
    if crate::shell::session_beside(s) {
        return SESSION_BESIDE;
    }
    heiko_ui_shell::format::content_width_for(
        s.screen_width(),
        layout.is_phone(),
    )
}

pub(crate) fn plugin_page_width(
    s: &RuneShellState,
    layout: ShellLayout,
    framed: bool,
) -> f32 {
    heiko_ui_shell::format::plugin_page_width_for(
        s.screen_width(),
        layout.is_phone(),
        framed,
    )
}

#[cfg(test)]
mod tests {
    use heiko_ai::message::{EventCard, EventKind, EventPreview};

    use super::*;

    fn preview(kind: EventKind, trigger: &str) -> EventPreview {
        EventPreview {
            kind,
            trigger: trigger.to_owned(),
            id: "ev-1".to_owned(),
            time: "13:05:31".to_owned(),
        }
    }

    #[test]
    fn event_preview_formats_all_kinds_and_omits_empty_trigger_separator() {
        assert_eq!(
            format_event_preview(&preview(EventKind::Schedule, "morning")),
            "Scheduled check · morning"
        );
        assert_eq!(
            format_event_preview(&preview(EventKind::Schedule, "   ")),
            "Scheduled check"
        );
        assert_eq!(
            format_event_preview(&preview(EventKind::Command, "triage")),
            "Command · triage"
        );
        assert_eq!(
            format_event_preview(&preview(EventKind::Poll, "pulls")),
            "Update · pulls"
        );
        assert_eq!(
            format_event_preview(&preview(EventKind::Mcp, "github")),
            "Connected tool · github"
        );
        assert_eq!(
            format_event_preview(&preview(EventKind::Scheduled, "standup")),
            "Reminder · standup"
        );
        assert_eq!(
            format_event_preview(&preview(EventKind::Answer, "ask")),
            "Your reply"
        );
        assert_eq!(
            format_event_preview(&preview(EventKind::Change, "change")),
            "Change finished"
        );
        assert_eq!(
            format_event_preview(&preview(EventKind::Message, "message")),
            "Message from a teammate"
        );
    }

    #[test]
    fn single_event_card_uses_event_summary_instead_of_generic_count() {
        let card = EventCard {
            span: "13:05:31".to_owned(),
            events: vec![preview(EventKind::Message, "message")],
            omitted: 0,
        };
        assert_eq!(
            format_event_card_headline(&card),
            "Message from a teammate"
        );
        assert_eq!(format_event_card_summary(&card), "Message from a teammate");
    }

    #[test]
    fn multi_event_card_includes_count_summaries_and_truncation() {
        let card = EventCard {
            span: "13:05:31–13:06:00".to_owned(),
            events: vec![
                preview(EventKind::Schedule, "morning"),
                preview(EventKind::Command, "triage"),
                preview(EventKind::Message, "message"),
                preview(EventKind::Poll, "pulls"),
            ],
            omitted: 2,
        };
        assert_eq!(format_event_card_headline(&card), "6 events");
        assert_eq!(
            format_event_card_summary(&card),
            "6 events: Scheduled check · morning, Command · triage, Message from a teammate, + 3 more"
        );
    }

    #[hegel::test(test_cases = 80)]
    fn single_event_never_renders_as_generic_one_event(tc: hegel::TestCase) {
        use hegel::generators as gs;

        let kind_idx = tc.draw(gs::integers::<u8>().max_value(7));
        let kind = match kind_idx {
            0 => EventKind::Schedule,
            1 => EventKind::Command,
            2 => EventKind::Poll,
            3 => EventKind::Mcp,
            4 => EventKind::Message,
            5 => EventKind::Answer,
            6 => EventKind::Scheduled,
            _ => EventKind::Change,
        };
        let trigger = tc.draw(gs::text().max_size(24));
        let card = EventCard {
            span: "13:05:31".to_owned(),
            events: vec![preview(kind, &trigger)],
            omitted: 0,
        };
        let headline = format_event_card_headline(&card);
        let summary = format_event_card_summary(&card);
        assert_ne!(headline, "1 event");
        assert_eq!(headline, format_event_preview(&card.events[0]));
        assert_eq!(summary, headline);
        assert!(!headline.ends_with(" · "));
    }
}
