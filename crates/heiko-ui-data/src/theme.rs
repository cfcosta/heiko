//! Semantic tones and tool kinds (ADR 0055, ADR 0060).

use serde::{Deserialize, Serialize};

/// How something reads: the color a note, a status or a badge takes.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
pub enum Tone {
    #[default]
    Info,
    Warn,
    Danger,
    Good,
    Quiet,
}

impl Tone {
    /// The tone its Luau name says: `good`, `warn`, `bad` or `danger`,
    /// `info`, `quiet` or `neutral`.
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "good" => Self::Good,
            "warn" => Self::Warn,
            "bad" | "danger" => Self::Danger,
            "info" => Self::Info,
            "quiet" | "neutral" => Self::Quiet,
            _ => return None,
        })
    }

    /// [`Self::named`], falling back to [`Self::Quiet`] when unknown.
    pub fn from_luau_name(name: &str) -> Self {
        Self::named(name).unwrap_or(Self::Quiet)
    }
}

/// Semantic accent token a plugin declares for its name and notes
/// (ADR 0068). Maps onto the theme's curated palette rather than raw
/// colors so light/dark contrast stays consistent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Accent {
    Orange,
    Teal,
    Yellow,
    Cyan,
    Blue,
    Sky,
    Purple,
    Green,
}

impl Accent {
    pub const ALL: [Self; 8] = [
        Self::Orange,
        Self::Teal,
        Self::Yellow,
        Self::Cyan,
        Self::Blue,
        Self::Sky,
        Self::Purple,
        Self::Green,
    ];

    /// The accent its name says: `teal`, `orange`, etc.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|accent| accent.name() == name)
    }

    /// Its name, as a plugin declares it in `heiko.toml` or `heiko.plugin`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Orange => "orange",
            Self::Teal => "teal",
            Self::Yellow => "yellow",
            Self::Cyan => "cyan",
            Self::Blue => "blue",
            Self::Sky => "sky",
            Self::Purple => "purple",
            Self::Green => "green",
        }
    }
}

/// What a tool does (ADR 0060). It gives the tool's name its color, and
/// its plugin declares it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    /// Reads what is there: a file, a listing, a change.
    Look,
    /// Looks for something: grep, find, a memory recall.
    Search,
    /// Changes something: a file, a commit, an issue, a note.
    Change,
    /// Runs something: a command, a script.
    Run,
    /// Reaches outside: the web, an MCP server, a forge.
    Reach,
    /// Speaks with someone: the person, or an agent.
    People,
}

impl ToolKind {
    pub const ALL: [Self; 6] = [
        Self::Look,
        Self::Search,
        Self::Change,
        Self::Run,
        Self::Reach,
        Self::People,
    ];

    /// The kind its name says: `change`.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// Its name, as a plugin declares it: `change`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Look => "look",
            Self::Search => "search",
            Self::Change => "change",
            Self::Run => "run",
            Self::Reach => "reach",
            Self::People => "people",
        }
    }

    /// The kind of one of heiko's own tools, by its name; any MCP
    /// tool reaches. A plugin's tool declares its own.
    pub fn of(tool: &str) -> Option<Self> {
        Some(match tool {
            "read" | "ls" | "image" | "artifact_read" | "vcs_status"
            | "vcs_log" | "vcs_show" | "vcs_diff" | "pending_asks"
            | "scheduled" => Self::Look,
            "grep" | "find" => Self::Search,
            "edit" | "write" | "vcs_commit" | "vcs_describe" | "vcs_new"
            | "vcs_restore" | "vcs_undo" | "vcs_resolve" | "vcs_land"
            | "artifact_grant" | "artifact_prune" | "schedule"
            | "unschedule" => Self::Change,
            "exec_command" | "write_stdin" | "codemode" => Self::Run,
            "http" | "notify" => Self::Reach,
            "ask" | "agent_send" | "spawn" | "wait" => Self::People,
            _ if tool.starts_with("mcp__") => Self::Reach,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luau_tone_names_parse_danger_info_and_unknown_cleanly() {
        assert_eq!(Tone::from_luau_name("good"), Tone::Good);
        assert_eq!(Tone::from_luau_name("warn"), Tone::Warn);
        assert_eq!(Tone::from_luau_name("bad"), Tone::Danger);
        assert_eq!(Tone::from_luau_name("danger"), Tone::Danger);
        assert_eq!(Tone::from_luau_name("info"), Tone::Info);
        assert_eq!(Tone::from_luau_name("quiet"), Tone::Quiet);
        assert_eq!(Tone::from_luau_name("neutral"), Tone::Quiet);
        assert_eq!(Tone::named("other"), None);
        assert_eq!(Tone::from_luau_name("other"), Tone::Quiet);
    }
}
