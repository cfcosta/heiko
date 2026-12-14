#![allow(dead_code)]

//! Shared `#[derive(Deserialize)]` plugin-state mirror types and parsers for
//! `luau_root/*.rs`.
//!
//! Keeps `heiko-ui-rune` decoupled from plugin crates while eliminating
//! duplicated mirror structs across `heiko-agents`, `heiko-codemode`,
//! `heiko-vcs`, `heiko-direnv`, `heiko-tools`, and `heiko-mcp` adapters.

/// Mirrors for `heiko-agents` catalog `plugin_data` and `Settings`.
pub(super) mod agents {
    use heiko_ui_state::workspace::headless::HeadlessWorkspace;
    use serde::{Deserialize, Serialize};
    use serde_json::Value;

    pub(crate) const PLUGIN: &str = "heiko-agents";
    pub(crate) const DEFAULT_DAILY_CAP: u64 = 1_000_000;
    pub(crate) const DEFAULT_WINDOW_SECS: u64 = 30;

    /// Lightweight deserialization of `heiko-agents`'s catalog `plugin_data`.
    /// Intentionally omits any secret values so private key material is never
    /// retained or projected; only secret names and `set` flags are decoded.
    #[derive(Debug, Default, Deserialize)]
    pub(crate) struct OverviewData {
        #[serde(default)]
        pub(crate) agents: Vec<AgentData>,
    }

    #[derive(Debug, Deserialize)]
    pub(crate) struct AgentData {
        pub(crate) name: String,
        #[serde(default)]
        pub(crate) purpose: String,
        #[serde(default)]
        pub(crate) status: StatusData,
        #[serde(default)]
        pub(crate) versions: Vec<VersionData>,
        #[serde(default)]
        pub(crate) triggers: Vec<TriggerData>,
        #[serde(default)]
        pub(crate) scheduled: Vec<ScheduledData>,
        #[serde(default)]
        pub(crate) used_today: u64,
        #[serde(default)]
        pub(crate) cap_today: u64,
        #[serde(default)]
        pub(crate) queued: usize,
        #[serde(default)]
        pub(crate) model: String,
        #[serde(default)]
        pub(crate) effort: String,
        #[serde(default)]
        pub(crate) last: Option<LastData>,
        #[serde(default)]
        pub(crate) chat: Option<String>,
        #[serde(default)]
        pub(crate) sandbox: Option<String>,
        #[serde(default)]
        pub(crate) notices: Vec<NoticeData>,
        #[serde(default)]
        pub(crate) secrets: Vec<SecretData>,
    }

    #[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
    #[serde(tag = "state", rename_all = "snake_case")]
    pub(crate) enum StatusData {
        #[default]
        Waiting,
        Working,
        Paused,
        AtCap,
        Broken {
            #[serde(default)]
            error: String,
        },
    }

    #[derive(Debug, Deserialize)]
    pub(crate) struct SecretData {
        pub(crate) name: String,
        #[serde(default)]
        pub(crate) set: bool,
    }

    #[derive(Debug, Deserialize)]
    pub(crate) struct TestResultData {
        #[serde(default)]
        pub(crate) passed: bool,
    }

    #[derive(Debug, Deserialize)]
    pub(crate) struct VersionData {
        #[serde(default)]
        pub(crate) commit: String,
        #[serde(default)]
        pub(crate) summary: String,
        #[serde(default)]
        pub(crate) tests: Vec<TestResultData>,
        #[serde(default)]
        pub(crate) live: bool,
        #[serde(default)]
        pub(crate) error: Option<String>,
    }

    #[derive(Debug, Deserialize)]
    pub(crate) struct TriggerData {
        #[serde(default)]
        pub(crate) name: String,
        pub(crate) kind: TriggerKindData,
        #[serde(default)]
        pub(crate) last: Option<i64>,
        #[serde(default)]
        pub(crate) next: Option<i64>,
        #[serde(default)]
        pub(crate) error: Option<String>,
        #[serde(default)]
        pub(crate) live: Option<bool>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub(crate) enum TriggerKindData {
        Schedule {
            #[serde(default)]
            every: Option<String>,
            #[serde(default)]
            at: Option<String>,
            #[serde(default)]
            days: Vec<String>,
        },
        Command {
            command: String,
            #[serde(default)]
            hint: Option<String>,
        },
        Poll {
            source: String,
            every: String,
        },
        Stream {
            url: String,
        },
        Mcp {
            server: String,
            uri: String,
        },
        Message,
    }

    #[derive(Debug, Deserialize)]
    pub(crate) struct ScheduledData {
        #[serde(default)]
        pub(crate) name: String,
        #[serde(default)]
        pub(crate) note: String,
        #[serde(default)]
        pub(crate) when: Option<WhenData>,
        #[serde(default)]
        pub(crate) next: i64,
    }

    #[derive(Debug, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub(crate) enum WhenData {
        Once {
            #[serde(default)]
            at: i64,
        },
        Every {
            every: String,
        },
        Daily {
            at: String,
            #[serde(default)]
            days: Vec<String>,
        },
    }

    #[derive(Debug, Deserialize)]
    pub(crate) struct LastData {
        pub(crate) at: i64,
        pub(crate) line: String,
    }

    #[derive(Debug, Deserialize)]
    pub(crate) struct NoticeData {
        #[serde(default)]
        pub(crate) id: String,
        #[serde(default)]
        pub(crate) at: i64,
        #[serde(default)]
        pub(crate) text: String,
        #[serde(default)]
        pub(crate) choices: Option<Vec<String>>,
    }

    /// Mirror of `heiko-agents::Settings` JSON shape.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(default)]
    pub(crate) struct StoredSettings {
        pub(crate) model: Option<String>,
        pub(crate) effort: Option<String>,
        pub(crate) daily_cap: u64,
        pub(crate) window_secs: u64,
        pub(crate) extra_today: u64,
        pub(crate) extra_day: Option<String>,
    }

    impl Default for StoredSettings {
        fn default() -> Self {
            Self {
                model: None,
                effort: None,
                daily_cap: DEFAULT_DAILY_CAP,
                window_secs: DEFAULT_WINDOW_SECS,
                extra_today: 0,
                extra_day: None,
            }
        }
    }

    pub(crate) fn read_overview(
        workspace: &HeadlessWorkspace,
    ) -> Option<OverviewData> {
        let raw = workspace.synced.catalog.plugin_data.get(PLUGIN)?;
        serde_json::from_value(raw.json().clone()).ok()
    }

    pub(crate) fn project_agent_name(
        workspace: &HeadlessWorkspace,
        project_id: &str,
    ) -> Option<String> {
        workspace
            .synced
            .catalog
            .projects
            .iter()
            .find(|project| project.id.as_str() == project_id)
            .and_then(|project| project.plugins.get(PLUGIN))
            .and_then(|value| value.json().get("agent"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
    }
}

/// Mirrors for `heiko-codemode` folded run state and tool details.
pub(super) mod codemode {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Serialize};
    use serde_json::Value;

    #[derive(Default, Deserialize)]
    #[serde(default)]
    pub(crate) struct StoreWritesMirror {
        pub(crate) set: BTreeMap<String, Value>,
        pub(crate) delete: Vec<String>,
    }

    #[derive(Debug, Clone, Default, PartialEq, Deserialize)]
    #[serde(default)]
    pub(crate) struct CodemodeDefinition {
        pub(crate) name: String,
        pub(crate) version: String,
        pub(crate) source: String,
        pub(crate) signatures: Value,
        pub(crate) dependencies: BTreeMap<String, String>,
    }

    #[derive(Debug, Clone, Default, PartialEq, Deserialize)]
    #[serde(default)]
    pub(crate) struct CodemodeTestReport {
        pub(crate) passed: bool,
    }

    #[derive(Debug, Clone, Default, PartialEq, Deserialize)]
    #[serde(default)]
    pub(crate) struct CodemodeModuleTest {
        pub(crate) result: CodemodeTestReport,
    }

    #[derive(Debug, Clone, Default, PartialEq, Deserialize)]
    #[serde(default)]
    pub(crate) struct CodemodeLibrary {
        pub(crate) versions: BTreeMap<String, CodemodeDefinition>,
        pub(crate) selected: BTreeMap<String, String>,
        pub(crate) tests: BTreeMap<String, Vec<CodemodeModuleTest>>,
    }

    #[derive(Debug, Clone, Default, PartialEq, Deserialize)]
    #[serde(default)]
    pub(crate) struct CodemodeRepositoryPin {
        pub(crate) owner: String,
        pub(crate) selected: BTreeMap<String, String>,
        pub(crate) versions: BTreeMap<String, CodemodeDefinition>,
    }

    #[derive(Debug, Clone, Default, PartialEq, Deserialize)]
    #[serde(default)]
    pub(crate) struct CodemodePromotionRequest {
        pub(crate) id: String,
        pub(crate) owner: String,
        pub(crate) repository_scope: String,
        pub(crate) repository_key: String,
        pub(crate) root: CodemodeDefinition,
        pub(crate) versions: BTreeMap<String, CodemodeDefinition>,
        pub(crate) tests: Vec<Value>,
        pub(crate) digest: String,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub(crate) enum CodemodePromotionDecision {
        Approved,
        Declined,
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
    #[serde(default)]
    pub(crate) struct CodemodePromotionTerminal {
        pub(crate) request_id: String,
        pub(crate) owner: String,
        pub(crate) digest: String,
        pub(crate) decision: Option<CodemodePromotionDecision>,
    }

    #[derive(Debug, Clone, PartialEq, Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case")]
    pub(crate) enum CodemodePromotionRecord {
        Requested(Box<CodemodePromotionRequest>),
        Decided(CodemodePromotionTerminal),
    }

    #[derive(Debug, Clone, Default, PartialEq, Deserialize)]
    #[serde(default)]
    pub(crate) struct CodemodeState {
        pub(crate) store: BTreeMap<String, Value>,
        pub(crate) writes: usize,
        pub(crate) modules: CodemodeLibrary,
        pub(crate) repository_pins: BTreeMap<String, CodemodeRepositoryPin>,
        pub(crate) promotions: Vec<CodemodePromotionRecord>,
    }
}

/// Mirrors for `heiko-vcs` tool details and landed plugin state.
pub(super) mod vcs {
    use heiko_ui_client::vcs_landed::{FileKind, LandingState};
    use heiko_ui_plugin::vcs::{ChangeInfo, FileChange};
    use serde::Deserialize;

    #[derive(Deserialize)]
    pub(crate) struct StatusDetails {
        pub(crate) working_copy: ChangeInfo,
        #[serde(default)]
        pub(crate) parents: Vec<ChangeInfo>,
        pub(crate) changes: Vec<FileChange>,
        #[serde(default)]
        pub(crate) conflicts: Vec<String>,
        #[serde(default)]
        pub(crate) too_large: Vec<TooLargeDetails>,
        pub(crate) diff: String,
        pub(crate) truncated: bool,
    }

    #[derive(Deserialize)]
    pub(crate) struct TooLargeDetails {
        pub(crate) path: String,
        pub(crate) size: u64,
        pub(crate) max_size: u64,
    }

    #[derive(Deserialize)]
    pub(crate) struct DiffAuthor {
        pub(crate) name: String,
    }

    #[derive(Deserialize)]
    pub(crate) struct DiffDetails {
        pub(crate) change: ChangeInfo,
        pub(crate) files: Vec<FileChange>,
        pub(crate) diff: String,
        pub(crate) truncated: bool,
        #[serde(default)]
        pub(crate) parents: Vec<ChangeInfo>,
        pub(crate) author: Option<DiffAuthor>,
    }

    #[derive(Deserialize)]
    pub(crate) struct LogDetails {
        pub(crate) changes: Vec<ChangeInfo>,
        pub(crate) more: bool,
    }

    #[derive(Deserialize)]
    pub(crate) struct CommitDetails {
        pub(crate) committed: ChangeInfo,
        pub(crate) working_copy: ChangeInfo,
        pub(crate) parent: Option<ChangeInfo>,
        pub(crate) files: Vec<FileChange>,
        pub(crate) diff: String,
        pub(crate) truncated: bool,
        #[serde(default)]
        pub(crate) left_files: Vec<FileChange>,
        #[serde(default)]
        pub(crate) left_diff: String,
        #[serde(default)]
        pub(crate) left_truncated: bool,
    }

    #[derive(Debug, Default, Deserialize)]
    pub(crate) struct VcsPluginState {
        #[serde(default)]
        pub(crate) landed: Vec<RawLanding>,
    }

    #[derive(Debug, Deserialize)]
    pub(crate) struct RawLanding {
        pub(crate) repo_id: String,
        #[serde(default)]
        pub(crate) repo_name: Option<String>,
        #[serde(default)]
        pub(crate) run_id: Option<String>,
        pub(crate) landing_id: String,
        #[serde(default)]
        pub(crate) landing_revision: String,
        #[serde(default = "default_landing_state")]
        pub(crate) state: LandingState,
        #[serde(default)]
        pub(crate) unavailable_reason: Option<String>,
        #[serde(default)]
        pub(crate) change_count: Option<usize>,
        #[serde(default)]
        pub(crate) file_count: Option<usize>,
        #[serde(default)]
        pub(crate) changes: Vec<RawChange>,
        #[serde(default)]
        pub(crate) files: Vec<RawFile>,
        #[serde(default)]
        pub(crate) truncated: bool,
    }

    fn default_landing_state() -> LandingState {
        LandingState::Ready
    }

    #[derive(Debug, Deserialize)]
    pub(crate) struct RawChange {
        pub(crate) change_id: String,
        #[serde(default)]
        pub(crate) short_id: Option<String>,
        #[serde(default)]
        pub(crate) first_line: Option<String>,
        #[serde(default)]
        pub(crate) description: Option<String>,
        #[serde(default)]
        pub(crate) is_tip: Option<bool>,
        #[serde(default)]
        pub(crate) conflict: bool,
        #[serde(default)]
        pub(crate) divergent: bool,
        #[serde(default)]
        pub(crate) empty: bool,
        #[serde(default)]
        pub(crate) bookmarks: Vec<String>,
    }

    #[derive(Debug, Deserialize)]
    pub(crate) struct RawFile {
        pub(crate) path: String,
        #[serde(default = "default_file_kind")]
        pub(crate) kind: FileKind,
        #[serde(default)]
        pub(crate) added: usize,
        #[serde(default)]
        pub(crate) removed: usize,
        #[serde(default)]
        pub(crate) conflicted: bool,
        #[serde(default)]
        pub(crate) binary: bool,
        #[serde(default)]
        pub(crate) unified: Option<String>,
    }

    fn default_file_kind() -> FileKind {
        FileKind::Modified
    }
}

/// Mirrors for `heiko-direnv` project data, settings, and live run records.
pub(super) mod direnv {
    use std::collections::BTreeMap;

    use serde::Deserialize;

    #[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub(crate) enum DirenvRecord {
        Asked {
            repo: String,
            envrc: String,
        },
        Loading {
            since: u64,
        },
        Loaded,
        Failed {
            status: String,
            output: String,
        },
        Denied,
        Off,
        #[serde(other)]
        Other,
    }

    #[derive(Debug, Default, Deserialize)]
    pub(crate) struct DirenvRunState {
        #[serde(default)]
        pub(crate) now: Option<DirenvRecord>,
    }

    #[derive(Debug, Default, Deserialize)]
    pub(crate) struct DirenvProjectData {
        #[serde(default)]
        pub(crate) envrc: Vec<String>,
        #[serde(default)]
        pub(crate) direnv: bool,
        #[serde(default)]
        pub(crate) digests: BTreeMap<String, String>,
        #[serde(default)]
        pub(crate) labels: BTreeMap<String, String>,
    }

    #[derive(Debug, Default, Deserialize)]
    pub(crate) struct DirenvStoredSettings {
        #[serde(default)]
        pub(crate) repos: BTreeMap<String, bool>,
    }
}

/// Mirrors for `heiko-tools` artifact grants and directory listing fallbacks.
pub(super) mod tools {
    use std::collections::BTreeMap;

    use serde::Deserialize;
    use serde_json::Value;

    #[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
    pub(crate) struct ToolsArtifactMetadata {
        pub(crate) id: String,
        pub(crate) digest: String,
        pub(crate) size_bytes: u64,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
    pub(crate) struct ToolsArtifactGrant {
        pub(crate) artifact: ToolsArtifactMetadata,
        pub(crate) owner_run_id: String,
        pub(crate) source: String,
        #[serde(default)]
        pub(crate) source_complete: Option<bool>,
    }

    #[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
    pub(crate) struct ToolsPluginState {
        #[serde(default)]
        pub(crate) grants: BTreeMap<String, ToolsArtifactGrant>,
        #[serde(default)]
        pub(crate) error: Option<String>,
    }

    #[derive(Deserialize)]
    pub(crate) struct DirEntryFallback {
        pub(crate) name: String,
        pub(crate) kind: String,
        #[serde(default)]
        pub(crate) size: Option<u64>,
        #[serde(default)]
        pub(crate) ignored: bool,
    }

    #[derive(Deserialize)]
    pub(crate) struct DirListingFallback {
        pub(crate) entries: Vec<DirEntryFallback>,
        pub(crate) truncated: bool,
    }

    impl DirListingFallback {
        pub(crate) fn parse(details: &Value) -> Option<Self> {
            let parsed: Self = serde_json::from_value(details.clone()).ok()?;
            let (mut dirs, files): (Vec<_>, Vec<_>) =
                parsed.entries.into_iter().partition(|e| e.kind == "dir");
            dirs.extend(files);
            Some(Self {
                entries: dirs,
                truncated: parsed.truncated,
            })
        }

        pub(crate) fn summary(&self) -> String {
            let dirs = self.entries.iter().filter(|e| e.kind == "dir").count();
            let files = self.entries.iter().filter(|e| e.kind != "dir").count();
            let bytes: u64 = self
                .entries
                .iter()
                .filter(|e| e.kind != "dir" && !e.ignored)
                .filter_map(|e| e.size)
                .sum();
            let mut parts = Vec::new();
            if dirs > 0 {
                parts.push(heiko_ui_data::format::counted(dirs, "folder"));
            }
            if files > 0 {
                parts.push(heiko_ui_data::format::counted(files, "file"));
                parts.push(format_bytes(bytes));
            }
            if parts.is_empty() {
                return "empty".into();
            }
            parts.join(" · ")
        }
    }

    pub(crate) fn format_bytes(bytes: u64) -> String {
        const KB: f64 = 1024.0;
        if bytes < 1024 {
            return format!("{bytes} B");
        }
        let kb = bytes as f64 / KB;
        let mb = kb / KB;
        if (kb * 10.0).round() < 100.0 {
            format!("{kb:.1} KB")
        } else if kb.round() < KB {
            format!("{kb:.0} KB")
        } else if (mb * 10.0).round() < KB * 10.0 {
            format!("{mb:.1} MB")
        } else {
            format!("{:.1} GB", mb / KB)
        }
    }
}

/// Shared `heiko-mcp` JSON mirror structs and tool-name parser.
pub(super) mod mcp {
    use heiko_ui_client::contract::valid_server_name;
    use serde::Deserialize;
    use serde_json::Value;

    #[derive(Debug, Default, Clone, Deserialize)]
    #[serde(default)]
    pub(crate) struct McpAuthInfo {
        pub(crate) signed_in: bool,
    }

    #[derive(Debug, Default, Clone, Deserialize)]
    #[serde(default)]
    pub(crate) struct McpServerRow {
        pub(crate) name: String,
        pub(crate) defined: Option<String>,
        pub(crate) enabled: bool,
        pub(crate) state: Option<String>,
        pub(crate) off: Option<String>,
        pub(crate) entry: Option<Value>,
        pub(crate) auth: Option<McpAuthInfo>,
    }

    pub(crate) fn parse_mcp_tool_name(tool: &str) -> Option<(&str, &str)> {
        let rest = tool.strip_prefix("mcp__")?;
        let (server, tool_name) = rest.split_once("__")?;
        if !valid_server_name(server) || tool_name.is_empty() {
            return None;
        }
        Some((server, tool_name))
    }
}
