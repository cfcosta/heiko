//! Stable conversation names from the first nonempty line of an issue or request.
const MAX_CHARS: usize = 96;
pub const UNTITLED: &str = "Untitled";

pub fn from_text(task: &str) -> String {
    let line = task
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if line.is_empty() {
        return UNTITLED.into();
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

    #[test]
    fn first_nonempty_line_is_normalized_and_cut_at_character_boundaries() {
        assert_eq!(from_text(" \n "), "Untitled");
        assert_eq!(
            from_text("\n  fix  the  build \n details"),
            "fix the build"
        );
        assert_eq!(
            from_text("help me plan a trip to greece from GRU in march"),
            "help me plan a trip to greece from GRU in march"
        );
        assert_eq!(from_text(&"界".repeat(MAX_CHARS)), "界".repeat(MAX_CHARS));
        assert_eq!(
            from_text(&"界".repeat(MAX_CHARS + 1)),
            format!("{}…", "界".repeat(MAX_CHARS - 1))
        );
    }
}
