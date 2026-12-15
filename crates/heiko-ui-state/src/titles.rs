//! A run's title until one is written: the first line of what it is
//! about. Writing one is the `heiko.title` slot's (ADR 0045; heiko-titles
//! fills it), from [`task`].

pub use heiko_ui_plugin::title::MAX_CHARS;

/// What a run on `prompt` is about: the goal's words for a `/goal`,
/// the prompt itself otherwise.
pub fn task(prompt: &str) -> String {
    crate::plugins::read_prompt(prompt).unwrap_or_else(|| prompt.to_owned())
}

/// What a run shows until its title is written: the first line of
/// what it is about, cut at [`MAX_CHARS`] with an ellipsis.
pub fn placeholder(prompt: &str) -> String {
    format_placeholder(&task(prompt))
}

/// [`placeholder`] without consulting the local plugin registry: what a
/// pluginless phone computes until the computer's title arrives.
pub(crate) fn placeholder_plain(prompt: &str) -> String {
    format_placeholder(prompt)
}

fn format_placeholder(task: &str) -> String {
    let line = task
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if line.is_empty() {
        return "Untitled".into();
    }
    if line.chars().count() <= MAX_CHARS {
        return line;
    }
    let cut: String = line.chars().take(MAX_CHARS - 1).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A goal's run is titled and asked about by its condition, not the
    /// command.
    #[test]
    fn a_goal_is_titled_by_its_condition() {
        crate::plugins::test_fixtures::install();
        let goal = "/goal --continuations 3 all tests pass";
        assert_eq!(task(goal), "all tests pass");
        assert_eq!(placeholder(goal), "all tests pass");
    }
}
