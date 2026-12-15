//! What a caller reads about its sub-agents in jj's words: the notes
//! after a sub-agent's answer ([`landing_note`], [`kept_note`]), and
//! what `spawn` says of the caller's commits ([`spawn_notes`]). The
//! sub-agents themselves are the kernel's
//! (`heiko_ui_plugin::sub_agents`).

use heiko_agent::event::LimitKind;
use heiko_ui_plugin::vcs::SpawnNotes;

use crate::Landing;

/// What `spawn`'s description says in jj's words.
pub fn spawn_notes() -> SpawnNotes {
    SpawnNotes {
        commit_first: "commit your work with `vcs_commit` first".into(),
        kept: "the report names its changes, for you to read with \
               `vcs_show` and take files from with `vcs_restore` `from`; \
               heiko drops them when it next starts"
            .into(),
    }
}

/// What the caller reads about a landing, after the sub-agent's answer:
/// whether a limit cut the sub-agent short, how many changes landed, and
/// the paths this landing left in conflict (`brought`), not those the
/// caller's head held already.
pub fn landing_note(
    landing: &Landing,
    brought: &[String],
    limit: Option<LimitKind>,
) -> String {
    let short = cut_short(limit);
    format!("[{short}{}]", landed_note(landing, brought))
}

/// What a note says first when `limit` cut the sub-agent short.
fn cut_short(limit: Option<LimitKind>) -> &'static str {
    match limit {
        Some(LimitKind::Turns) => "It stopped at its turn limit. ",
        Some(LimitKind::Tokens) => "It stopped at its token limit. ",
        Some(LimitKind::Time) => "It stopped at its time limit. ",
        None => "",
    }
}

/// What the caller reads about a sub-agent kept off its work, after its
/// answer: whether a limit cut it short, and its changes, to read and
/// take files from.
pub fn kept_note(changes: &[String], limit: Option<LimitKind>) -> String {
    let short = cut_short(limit);
    let kept = match changes {
        [] => "It changed no files.".to_owned(),
        [one] => format!(
            "Its change {one} was kept beside yours, not landed: read it \
             with `vcs_show`, and take files from it with `vcs_restore` \
             `from`. heiko drops it when it next starts."
        ),
        many => format!(
            "Its {} changes were kept beside yours, not landed, oldest \
             first: {}. The last holds all its files: read them with \
             `vcs_show`, and take files with `vcs_restore` `from` it. heiko \
             drops them when it next starts.",
            many.len(),
            many.join(", ")
        ),
    };
    format!("[{short}{kept}]")
}

fn landed_note(landing: &Landing, brought: &[String]) -> String {
    let landed = match landing.changes.len() {
        0 => return "It changed no files.".to_owned(),
        1 => "Its 1 change landed on top of yours".to_owned(),
        n => format!("Its {n} changes landed on top of yours"),
    };
    if brought.is_empty() {
        return format!("{landed}.");
    }
    format!(
        "{landed}, with conflicts in {}: resolve their conflict markers, \
         then commit.",
        brought.join(", ")
    )
}
