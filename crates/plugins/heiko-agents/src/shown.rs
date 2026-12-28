//! How every interface words an agent: its state, what wakes it, and
//! when, said relative to now so no window needs the host's time zone.

use crate::valid_name;

/// Now, in seconds since the epoch.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

/// `at` said from `now`: `in 6m`, `4m ago`, `now`.
pub fn relative(at: i64, now: i64) -> String {
    let gap = at - now;
    let span = |seconds: i64| match seconds {
        ..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    };
    match gap {
        -59..=59 => "now".to_owned(),
        60.. => format!("in {}", span(gap)),
        _ => format!("{} ago", span(-gap)),
    }
}

/// A name for an agent that does what `purpose` says: its first words
/// that name something, joined by dashes, or `agent`.
pub fn suggest_name(purpose: &str) -> String {
    const SKIP: [&str; 16] = [
        "a", "an", "the", "and", "or", "to", "of", "for", "in", "on", "my",
        "me", "it", "every", "each", "when",
    ];
    let words: Vec<String> = purpose
        .split(|c: char| !c.is_ascii_alphanumeric())
        .map(str::to_ascii_lowercase)
        .filter(|word| !word.is_empty() && !SKIP.contains(&word.as_str()))
        .take(3)
        .collect();
    let mut name = words.join("-");
    name.truncate(40);
    let name = name.trim_end_matches('-').to_owned();
    if valid_name(&name) {
        name
    } else {
        "agent".to_owned()
    }
}
