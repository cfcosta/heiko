//! Shared pure wire DTOs and formatters for built-in plugins (`heiko-agents`,
//! `heiko-codemode`, `heiko-vcs`, `heiko-direnv`, `heiko-tools`, `heiko-mcp`).
//!
//! Keeps `heiko-ui-rune` decoupled from plugin crates (ADR 0069) while giving
//! plugins and UI adapters a single source of truth for wire schemas and
//! pure summary/path formatters.

/// Wire DTOs for `heiko-agents` catalog `plugin_data` and `Settings`.
pub mod agents {
    use serde::{Deserialize, Serialize};

    pub const PLUGIN: &str = "heiko-agents";
    pub const DEFAULT_DAILY_CAP: u64 = 1_000_000;
    pub const DEFAULT_WINDOW_SECS: u64 = 30;

    /// Lightweight deserialization of `heiko-agents`'s catalog `plugin_data`.
    /// Intentionally omits any secret values so private key material is never
    /// retained or projected; only secret names and `set` flags are decoded.
    #[derive(
        Debug, Default, Deserialize, minicbor::Encode, minicbor::Decode,
    )]
    pub struct OverviewData {
        #[n(0)]
        #[serde(default)]
        pub agents: Vec<AgentData>,
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct AgentData {
        #[n(0)]
        pub name: String,
        #[n(1)]
        #[serde(default)]
        pub purpose: String,
        #[n(2)]
        #[serde(default)]
        pub status: StatusData,
        #[n(3)]
        #[serde(default)]
        pub versions: Vec<VersionData>,
        #[n(4)]
        #[serde(default)]
        pub triggers: Vec<TriggerData>,
        #[n(5)]
        #[serde(default)]
        pub scheduled: Vec<ScheduledData>,
        #[n(6)]
        #[serde(default)]
        pub used_today: u64,
        #[n(7)]
        #[serde(default)]
        pub cap_today: u64,
        #[n(8)]
        #[serde(default)]
        pub queued: usize,
        #[n(9)]
        #[serde(default)]
        pub model: String,
        #[n(10)]
        #[serde(default)]
        pub effort: String,
        #[n(11)]
        #[serde(default)]
        pub last: Option<LastData>,
        #[n(12)]
        #[serde(default)]
        pub chat: Option<String>,
        #[n(13)]
        #[serde(default)]
        pub sandbox: Option<String>,
        #[n(14)]
        #[serde(default)]
        pub notices: Vec<NoticeData>,
        #[n(15)]
        #[serde(default)]
        pub secrets: Vec<SecretData>,
    }

    #[derive(
        Debug,
        Default,
        Clone,
        PartialEq,
        Eq,
        Deserialize,
        minicbor::Encode,
        minicbor::Decode,
    )]
    #[serde(tag = "state", rename_all = "snake_case")]
    pub enum StatusData {
        #[default]
        #[n(0)]
        Waiting,
        #[n(1)]
        Working,
        #[n(2)]
        Paused,
        #[n(3)]
        AtCap,
        #[n(4)]
        Broken {
            #[n(0)]
            #[serde(default)]
            error: String,
        },
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct SecretData {
        #[n(0)]
        pub name: String,
        #[n(1)]
        #[serde(default)]
        pub set: bool,
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct TestResultData {
        #[n(0)]
        #[serde(default)]
        pub passed: bool,
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct VersionData {
        #[n(0)]
        #[serde(default)]
        pub commit: String,
        #[n(1)]
        #[serde(default)]
        pub summary: String,
        #[n(2)]
        #[serde(default)]
        pub tests: Vec<TestResultData>,
        #[n(3)]
        #[serde(default)]
        pub live: bool,
        #[n(4)]
        #[serde(default)]
        pub error: Option<String>,
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct TriggerData {
        #[n(0)]
        #[serde(default)]
        pub name: String,
        #[n(1)]
        pub kind: TriggerKindData,
        #[n(2)]
        #[serde(default)]
        pub last: Option<i64>,
        #[n(3)]
        #[serde(default)]
        pub next: Option<i64>,
        #[n(4)]
        #[serde(default)]
        pub error: Option<String>,
        #[n(5)]
        #[serde(default)]
        pub live: Option<bool>,
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum TriggerKindData {
        #[n(0)]
        Schedule {
            #[n(0)]
            #[serde(default)]
            every: Option<String>,
            #[n(1)]
            #[serde(default)]
            at: Option<String>,
            #[n(2)]
            #[serde(default)]
            days: Vec<String>,
        },
        #[n(1)]
        Command {
            #[n(0)]
            command: String,
            #[n(1)]
            #[serde(default)]
            hint: Option<String>,
        },
        #[n(2)]
        Poll {
            #[n(0)]
            source: String,
            #[n(1)]
            every: String,
        },
        #[n(3)]
        Stream {
            #[n(0)]
            url: String,
        },
        #[n(4)]
        Mcp {
            #[n(0)]
            server: String,
            #[n(1)]
            uri: String,
        },
        #[n(5)]
        Message,
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct ScheduledData {
        #[n(0)]
        #[serde(default)]
        pub name: String,
        #[n(1)]
        #[serde(default)]
        pub note: String,
        #[n(2)]
        #[serde(default)]
        pub when: Option<WhenData>,
        #[n(3)]
        #[serde(default)]
        pub next: i64,
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum WhenData {
        #[n(0)]
        Once {
            #[n(0)]
            #[serde(default)]
            at: i64,
        },
        #[n(1)]
        Every {
            #[n(0)]
            every: String,
        },
        #[n(2)]
        Daily {
            #[n(0)]
            at: String,
            #[n(1)]
            #[serde(default)]
            days: Vec<String>,
        },
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct LastData {
        #[n(0)]
        pub at: i64,
        #[n(1)]
        pub line: String,
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct NoticeData {
        #[n(0)]
        #[serde(default)]
        pub id: String,
        #[n(1)]
        #[serde(default)]
        pub at: i64,
        #[n(2)]
        #[serde(default)]
        pub text: String,
        #[n(3)]
        #[serde(default)]
        pub choices: Option<Vec<String>>,
    }

    /// Wire shape of `heiko-agents::Settings`.
    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        Serialize,
        Deserialize,
        minicbor::Encode,
        minicbor::Decode,
    )]
    #[serde(default)]
    pub struct StoredSettings {
        #[n(0)]
        pub model: Option<String>,
        #[n(1)]
        pub effort: Option<String>,
        #[n(2)]
        pub daily_cap: u64,
        #[n(3)]
        pub window_secs: u64,
        #[n(4)]
        pub extra_today: u64,
        #[n(5)]
        pub extra_day: Option<String>,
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
}

/// Wire DTOs for `heiko-codemode` folded run state and tool details.
pub mod codemode {
    use std::collections::BTreeMap;

    use serde::Deserialize;
    use serde_json::Value;

    mod cbor_json_btree {
        use std::collections::BTreeMap;

        use minicbor::{Decoder, Encoder, data::Type};
        use serde_json::Value;

        pub fn encode<C, W: minicbor::encode::Write>(
            v: &BTreeMap<String, Value>,
            e: &mut Encoder<W>,
            ctx: &mut C,
        ) -> Result<(), minicbor::encode::Error<W::Error>> {
            e.map(v.len() as u64)?;
            for (k, val) in v {
                e.str(k)?;
                heiko_ai::cbor_json::encode(val, e, ctx)?;
            }
            Ok(())
        }

        pub fn decode<C>(
            d: &mut Decoder<'_>,
            ctx: &mut C,
        ) -> Result<BTreeMap<String, Value>, minicbor::decode::Error> {
            let len = d.map()?;
            let mut out = BTreeMap::new();
            match len {
                Some(n) => {
                    for _ in 0..n {
                        let k = d.str()?.to_owned();
                        let val = heiko_ai::cbor_json::decode(d, ctx)?;
                        out.insert(k, val);
                    }
                }
                None => {
                    while d.datatype()? != Type::Break {
                        let k = d.str()?.to_owned();
                        let val = heiko_ai::cbor_json::decode(d, ctx)?;
                        out.insert(k, val);
                    }
                    d.skip()?;
                }
            }
            Ok(out)
        }
    }

    #[derive(Default, Deserialize, minicbor::Encode, minicbor::Decode)]
    #[serde(default)]
    pub struct StoreWritesMirror {
        #[cbor(n(0), with = "cbor_json_btree")]
        pub set: BTreeMap<String, Value>,
        #[n(1)]
        pub delete: Vec<String>,
    }
}

/// Wire DTOs for `heiko-vcs` tool details and landed plugin state.
pub mod vcs {
    pub use heiko_ui_client::common::ChangeKind as FileKind;
    use serde::{Deserialize, Serialize};

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum LandingState {
        Ready,
        Empty,
        Unavailable,
    }

    use crate::vcs::{ChangeInfo, FileChange};

    #[derive(Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct StatusDetails {
        #[n(0)]
        pub working_copy: ChangeInfo,
        #[n(1)]
        #[serde(default)]
        pub parents: Vec<ChangeInfo>,
        #[n(2)]
        pub changes: Vec<FileChange>,
        #[n(3)]
        #[serde(default)]
        pub conflicts: Vec<String>,
        #[n(4)]
        #[serde(default)]
        pub too_large: Vec<TooLargeDetails>,
        #[n(5)]
        pub diff: String,
        #[n(6)]
        pub truncated: bool,
    }

    #[derive(Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct TooLargeDetails {
        #[n(0)]
        pub path: String,
        #[n(1)]
        pub size: u64,
        #[n(2)]
        pub max_size: u64,
    }

    #[derive(Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct DiffAuthor {
        #[n(0)]
        pub name: String,
    }

    #[derive(Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct DiffDetails {
        #[n(0)]
        pub change: ChangeInfo,
        #[n(1)]
        pub files: Vec<FileChange>,
        #[n(2)]
        pub diff: String,
        #[n(3)]
        pub truncated: bool,
        #[n(4)]
        #[serde(default)]
        pub parents: Vec<ChangeInfo>,
        #[n(5)]
        pub author: Option<DiffAuthor>,
    }

    #[derive(Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct LogDetails {
        #[n(0)]
        pub changes: Vec<ChangeInfo>,
        #[n(1)]
        pub more: bool,
    }

    #[derive(Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct CommitDetails {
        #[n(0)]
        pub committed: ChangeInfo,
        #[n(1)]
        pub working_copy: ChangeInfo,
        #[n(2)]
        pub parent: Option<ChangeInfo>,
        #[n(3)]
        pub files: Vec<FileChange>,
        #[n(4)]
        pub diff: String,
        #[n(5)]
        pub truncated: bool,
        #[n(6)]
        #[serde(default)]
        pub left_files: Vec<FileChange>,
        #[n(7)]
        #[serde(default)]
        pub left_diff: String,
        #[n(8)]
        #[serde(default)]
        pub left_truncated: bool,
    }

    #[derive(Debug, Default, Deserialize)]
    pub struct VcsPluginState {
        #[serde(default)]
        pub landed: Vec<RawLanding>,
    }

    #[derive(Debug, Deserialize)]
    pub struct RawLanding {
        pub repo_id: String,
        #[serde(default)]
        pub repo_name: Option<String>,
        #[serde(default)]
        pub run_id: Option<String>,
        pub landing_id: String,
        #[serde(default)]
        pub landing_revision: String,
        #[serde(default = "default_landing_state")]
        pub state: LandingState,
        #[serde(default)]
        pub unavailable_reason: Option<String>,
        #[serde(default)]
        pub change_count: Option<usize>,
        #[serde(default)]
        pub file_count: Option<usize>,
        #[serde(default)]
        pub changes: Vec<RawChange>,
        #[serde(default)]
        pub files: Vec<RawFile>,
        #[serde(default)]
        pub truncated: bool,
    }

    fn default_landing_state() -> LandingState {
        LandingState::Ready
    }

    #[derive(Debug, Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct RawChange {
        #[n(0)]
        pub change_id: String,
        #[n(1)]
        #[serde(default)]
        pub short_id: Option<String>,
        #[n(2)]
        #[serde(default)]
        pub first_line: Option<String>,
        #[n(3)]
        #[serde(default)]
        pub description: Option<String>,
        #[n(4)]
        #[serde(default)]
        pub is_tip: Option<bool>,
        #[n(5)]
        #[serde(default)]
        pub conflict: bool,
        #[n(6)]
        #[serde(default)]
        pub divergent: bool,
        #[n(7)]
        #[serde(default)]
        pub empty: bool,
        #[n(8)]
        #[serde(default)]
        pub bookmarks: Vec<String>,
    }

    #[derive(Debug, Deserialize)]
    pub struct RawFile {
        pub path: String,
        #[serde(default = "default_file_kind")]
        pub kind: FileKind,
        #[serde(default)]
        pub added: usize,
        #[serde(default)]
        pub removed: usize,
        #[serde(default)]
        pub conflicted: bool,
        #[serde(default)]
        pub binary: bool,
        #[serde(default)]
        pub unified: Option<String>,
    }

    fn default_file_kind() -> FileKind {
        FileKind::Modified
    }
}

/// Wire DTOs for `heiko-direnv` project data, settings, and live run records.
pub mod direnv {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Serialize};

    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        Deserialize,
        minicbor::Encode,
        minicbor::Decode,
    )]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum DirenvRecord {
        #[n(0)]
        Asked {
            #[n(0)]
            repo: String,
            #[n(1)]
            envrc: String,
        },
        #[n(1)]
        Loading {
            #[n(0)]
            since: u64,
        },
        #[n(2)]
        Loaded,
        #[n(3)]
        Failed {
            #[n(0)]
            status: String,
            #[n(1)]
            output: String,
        },
        #[n(4)]
        Denied,
        #[n(5)]
        Off,
        #[n(6)]
        #[serde(other)]
        Other,
    }

    #[derive(
        Debug, Default, Deserialize, minicbor::Encode, minicbor::Decode,
    )]
    pub struct DirenvRunState {
        #[n(0)]
        #[serde(default)]
        pub now: Option<DirenvRecord>,
    }

    #[derive(
        Debug, Default, Deserialize, minicbor::Encode, minicbor::Decode,
    )]
    pub struct DirenvProjectData {
        #[n(0)]
        #[serde(default)]
        pub envrc: Vec<String>,
        #[n(1)]
        #[serde(default)]
        pub direnv: bool,
        #[n(2)]
        #[serde(default)]
        pub digests: BTreeMap<String, String>,
        #[n(3)]
        #[serde(default)]
        pub labels: BTreeMap<String, String>,
    }

    #[derive(
        Debug,
        Clone,
        Default,
        PartialEq,
        Eq,
        Serialize,
        Deserialize,
        minicbor::Encode,
        minicbor::Decode,
    )]
    pub struct DirenvStoredSettings {
        #[n(0)]
        #[serde(default)]
        pub repos: BTreeMap<String, bool>,
    }
}

/// Wire DTOs and pure summary/listing helpers for `heiko-tools`.
pub mod tools {
    use std::collections::BTreeMap;

    pub use heiko_ui_data::format::size as format_bytes;
    use serde::Deserialize;
    use serde_json::Value;

    use crate::{CallData, step};

    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        Deserialize,
        minicbor::Encode,
        minicbor::Decode,
    )]
    pub struct ToolsArtifactMetadata {
        #[n(0)]
        pub id: String,
        #[n(1)]
        pub digest: String,
        #[n(2)]
        pub size_bytes: u64,
    }

    #[derive(
        Debug,
        Clone,
        PartialEq,
        Eq,
        Deserialize,
        minicbor::Encode,
        minicbor::Decode,
    )]
    pub struct ToolsArtifactGrant {
        #[n(0)]
        pub artifact: ToolsArtifactMetadata,
        #[n(1)]
        pub owner_run_id: String,
        #[n(2)]
        pub source: String,
        #[n(3)]
        #[serde(default)]
        pub source_complete: Option<bool>,
    }

    #[derive(
        Debug,
        Default,
        Clone,
        PartialEq,
        Eq,
        Deserialize,
        minicbor::Encode,
        minicbor::Decode,
    )]
    pub struct ToolsPluginState {
        #[n(0)]
        #[serde(default)]
        pub grants: BTreeMap<String, ToolsArtifactGrant>,
        #[n(1)]
        #[serde(default)]
        pub error: Option<String>,
    }

    /// Compact title and quiet metadata for one artifact in the narrow inspector.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ArtifactSummary {
        pub title: String,
        pub meta: String,
    }

    pub fn short_prefix(text: &str, max_chars: usize) -> &str {
        match text.char_indices().nth(max_chars) {
            Some((idx, _)) => &text[..idx],
            None => text,
        }
    }

    fn strip_nix_store_hash(segment: &str) -> Option<&str> {
        let (hash, rest) = segment.split_once('-')?;
        (hash.len() == 32
            && hash.bytes().all(|b| b.is_ascii_alphanumeric())
            && !rest.is_empty())
        .then_some(rest)
    }

    pub fn extract_http_context(source: &str) -> Option<String> {
        let (method, url) = if let Some(rest) = source.strip_prefix("http ") {
            let (method, url) = rest.split_once(' ')?;
            (Some(method.trim()), url.trim())
        } else if source.starts_with("http://")
            || source.starts_with("https://")
        {
            (None, source)
        } else {
            return None;
        };
        let host = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .unwrap_or(url)
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
            .trim();
        match (method.filter(|m| !m.is_empty()), host.is_empty()) {
            (Some(m), false) => Some(format!("{m} {host}")),
            (Some(m), true) => Some(m.to_owned()),
            (None, false) => Some(host.to_owned()),
            (None, true) => None,
        }
    }

    /// Extracts only a safe basename and optional non-host parent directory,
    /// stripping `/nix/store/<hash>-` and host root prefixes.
    pub fn parse_source_path(source: &str) -> Option<(String, Option<String>)> {
        if source.is_empty()
            || source.starts_with("http ")
            || source.starts_with("http://")
            || source.starts_with("https://")
        {
            return None;
        }
        let looks_like_path = source.contains('/')
            || source.contains('\\')
            || (!source.chars().any(char::is_whitespace)
                && source.rsplit_once('.').is_some_and(|(stem, ext)| {
                    !stem.is_empty() && !ext.is_empty()
                }));
        if !looks_like_path {
            return None;
        }
        let segments: Vec<&str> = source
            .split(['/', '\\'])
            .filter(|seg| !seg.is_empty() && *seg != ".")
            .collect();
        if segments.is_empty() {
            return None;
        }
        if segments.len() >= 3 && segments[0] == "nix" && segments[1] == "store"
        {
            return if segments.len() == 3 {
                let name =
                    strip_nix_store_hash(segments[2]).unwrap_or(segments[2]);
                Some((name.to_owned(), None))
            } else {
                let basename = *segments.last()?;
                let parent = (segments.len() >= 5)
                    .then(|| segments[segments.len() - 2])
                    .filter(|dir| {
                        !dir.is_empty()
                            && *dir != ".."
                            && dir.chars().count() <= 24
                    })
                    .map(str::to_owned);
                Some((basename.to_owned(), parent))
            };
        }
        let basename = *segments.last()?;
        let parent = (segments.len() >= 2)
            .then(|| segments[segments.len() - 2])
            .filter(|dir| {
                !matches!(
                    *dir,
                    "" | "."
                        | ".."
                        | "home"
                        | "Users"
                        | "tmp"
                        | "var"
                        | "root"
                        | "private"
                ) && dir.chars().count() <= 24
            })
            .map(str::to_owned);
        Some((basename.to_owned(), parent))
    }

    /// Builds compact basename + size + 8-char hash summary for an artifact.
    pub fn artifact_summary(
        id: &str,
        digest: &str,
        size_bytes: u64,
        source: &str,
        source_complete: Option<bool>,
    ) -> ArtifactSummary {
        let short_id = short_prefix(id, 8);
        let short_digest = short_prefix(digest, 8);
        let source = source.trim();
        let (title, context) = match parse_source_path(source) {
            Some((basename, parent)) => (basename, parent),
            None => {
                let title = format!("Artifact {short_id}");
                let context = extract_http_context(source).or_else(|| {
                    (!source.is_empty()
                        && source != "unknown"
                        && source.chars().count() <= 24)
                        .then(|| source.to_owned())
                });
                (title, context)
            }
        };
        let mut parts = vec![format_bytes(size_bytes)];
        if !short_digest.is_empty() {
            parts.push(short_digest.to_owned());
        }
        if let Some(ctx) = context {
            parts.push(ctx);
        }
        if source_complete == Some(false) {
            parts.push("incomplete".into());
        }
        ArtifactSummary {
            title,
            meta: parts.join(" · "),
        }
    }

    #[derive(Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct DirEntryFallback {
        #[n(0)]
        pub name: String,
        #[n(1)]
        pub kind: String,
        #[n(2)]
        #[serde(default)]
        pub size: Option<u64>,
        #[n(3)]
        #[serde(default)]
        pub ignored: bool,
    }

    #[derive(Deserialize, minicbor::Encode, minicbor::Decode)]
    pub struct DirListingFallback {
        #[n(0)]
        pub entries: Vec<DirEntryFallback>,
        #[n(1)]
        pub truncated: bool,
    }

    impl DirListingFallback {
        pub fn parse(details: &Value) -> Option<Self> {
            let parsed: Self = serde_json::from_value(details.clone()).ok()?;
            let (mut dirs, files): (Vec<_>, Vec<_>) =
                parsed.entries.into_iter().partition(|e| e.kind == "dir");
            dirs.extend(files);
            Some(Self {
                entries: dirs,
                truncated: parsed.truncated,
            })
        }

        pub fn summary(&self) -> String {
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

    /// What a `read` gave the model: its lines, numbered from `first`, of a
    /// file `total` lines long.
    #[derive(Debug, PartialEq, Eq)]
    pub struct ReadView {
        pub first: usize,
        pub total: usize,
        pub lines: Vec<String>,
    }

    impl ReadView {
        /// A finished text read's; none for a failed call or an image. A
        /// result without the counts reads as the whole file.
        pub fn of(data: &CallData) -> Option<Self> {
            let result = data.result.as_ref().filter(|result| !result.error)?;
            let details = result.details.as_ref();
            let count = |key| {
                details
                    .and_then(|details| details.get(key))
                    .and_then(Value::as_u64)
                    .map(|n| n as usize)
            };
            if details
                .and_then(|details| details.get("kind"))
                .and_then(Value::as_str)
                .is_some_and(|kind| kind != "text")
            {
                return None;
            }
            let lines: Vec<String> = result
                .text
                .lines()
                .take(count("returned_lines").unwrap_or(usize::MAX))
                .map(|line| line.replace('\t', "    "))
                .collect();
            Some(Self {
                first: count("offset").unwrap_or(1).max(1),
                total: count("total_lines").unwrap_or(lines.len()),
                lines,
            })
        }

        /// The line's receipt (ADR 0060): `29 lines` for the whole file,
        /// `60 of 612 lines` for a part of it.
        pub fn label(&self) -> String {
            let shown = self.lines.len();
            if self.first == 1 && shown >= self.total {
                return step::counted(self.total, "line");
            }
            format!(
                "{} of {}",
                heiko_ui_data::format::grouped(shown),
                step::counted(self.total, "line")
            )
        }
    }

    /// What an `exec_command` or `write_stdin` call printed, line by line: the
    /// text the model got once it ended, else its output so far.
    pub fn output_lines(data: &CallData) -> Vec<String> {
        let text = match &data.result {
            Some(result) => result.text.as_str(),
            None => data.partial.as_deref().unwrap_or_default(),
        };
        text.lines().map(str::to_owned).collect()
    }

    /// The paths a `find` gave the model, without the notice after them.
    pub fn found(data: &CallData) -> Option<Vec<String>> {
        let result = data.result.as_ref().filter(|result| !result.error)?;
        if result.text == "No files found matching pattern" {
            return Some(Vec::new());
        }
        let paths = result
            .text
            .split_once("\n\n[")
            .map_or(result.text.as_str(), |(paths, _)| paths);
        Some(paths.lines().map(str::to_owned).collect())
    }

    /// One line a `grep` gave the model.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct GrepLine {
        pub path: String,
        pub number: usize,
        pub text: String,
        /// It matched; else it is context around a match.
        pub matched: bool,
    }

    /// The lines a `grep` gave the model, read back from its text:
    /// `path:12: text` for a match, `path-13- text` for context.
    pub fn grep_lines(data: &CallData) -> Option<Vec<GrepLine>> {
        let result = data.result.as_ref().filter(|result| !result.error)?;
        if result.text == "No matches found" {
            return Some(Vec::new());
        }
        let lines = result
            .text
            .split_once("\n\n[")
            .map_or(result.text.as_str(), |(lines, _)| lines);
        Some(lines.lines().filter_map(grep_line).collect())
    }

    pub fn grep_line(line: &str) -> Option<GrepLine> {
        line.char_indices().find_map(|(at, sep)| {
            let matched = match sep {
                ':' => true,
                '-' => false,
                _ => return None,
            };
            let rest = &line[at + 1..];
            let digits = rest.chars().take_while(char::is_ascii_digit).count();
            if digits == 0 {
                return None;
            }
            let text = rest[digits..].strip_prefix(sep)?.strip_prefix(' ')?;
            Some(GrepLine {
                path: line[..at].to_owned(),
                number: rest[..digits].parse().ok()?,
                text: text.to_owned(),
                matched,
            })
        })
    }

    /// What a `grep` looked for, when its matches can be found again
    /// without a regex engine: a literal, or literals with `|` between
    /// them.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Needles {
        literals: Vec<String>,
        ignore_case: bool,
    }

    impl Needles {
        /// The characters that make a pattern more than its own text.
        const META: &str = r"\.^$*+?()[]{}";

        /// From a `grep` call's arguments. None when the pattern is a regex
        /// that says more than literals and `|`.
        pub fn of(args: &Value) -> Option<Self> {
            let pattern = args.get("pattern")?.as_str()?;
            let flag = |key: &str| {
                args.get(key).and_then(Value::as_bool).unwrap_or(false)
            };
            let literals: Vec<String> = if flag("literal") {
                vec![pattern.to_owned()]
            } else {
                pattern.split('|').map(str::to_owned).collect()
            };
            let plain = flag("literal")
                || !pattern.chars().any(|c| Self::META.contains(c));
            (plain && literals.iter().all(|literal| !literal.is_empty())).then(
                || Self {
                    literals,
                    ignore_case: flag("ignoreCase"),
                },
            )
        }

        /// Where `text` holds one of the literals: the first and last byte
        /// of each place, counted from 1, as [`crate::tree::Node::Marked`] takes them.
        /// Without regard to case, only ASCII letters fold.
        pub fn spans(&self, text: &str) -> Vec<(u32, u32)> {
            let bytes = text.as_bytes();
            let found = |at: usize| {
                self.literals.iter().map(String::as_bytes).find(|literal| {
                    bytes[at..].get(..literal.len()).is_some_and(|window| {
                        if self.ignore_case {
                            window.eq_ignore_ascii_case(literal)
                        } else {
                            window == *literal
                        }
                    })
                })
            };
            let mut spans = Vec::new();
            let mut at = 0;
            while at < bytes.len() {
                match found(at) {
                    Some(literal) => {
                        spans
                            .push((at as u32 + 1, (at + literal.len()) as u32));
                        at += literal.len();
                    }
                    None => at += 1,
                }
            }
            spans
        }
    }

    /// What an `artifact_read` read: the artifact, and the bytes from
    /// `start` up to `end`, from its result's text.
    pub fn artifact_range(data: &CallData) -> Option<(String, u64, u64)> {
        let result = data.result.as_ref().filter(|result| !result.error)?;
        let rest = result.text.strip_prefix("Read artifact ")?;
        let (id, range) = rest.split_once(" at bytes ")?;
        let (start, end) = range.trim().split_once("..")?;
        Some((id.to_owned(), start.parse().ok()?, end.parse().ok()?))
    }
}

/// Shared `heiko-mcp` JSON wire DTOs and tool-name parser.
pub mod mcp {
    use heiko_ui_client::contract::valid_server_name;
    use serde::Deserialize;
    use serde_json::Value;

    #[derive(
        Debug, Default, Clone, Deserialize, minicbor::Encode, minicbor::Decode,
    )]
    #[serde(default)]
    pub struct McpAuthInfo {
        #[n(0)]
        pub signed_in: bool,
    }

    #[derive(
        Debug, Default, Clone, Deserialize, minicbor::Encode, minicbor::Decode,
    )]
    #[serde(default)]
    pub struct McpServerRow {
        #[n(0)]
        pub name: String,
        #[n(1)]
        pub defined: Option<String>,
        #[n(2)]
        pub enabled: bool,
        #[n(3)]
        pub state: Option<String>,
        #[n(4)]
        pub off: Option<String>,
        #[cbor(n(5), with = "heiko_ai::cbor_json::option")]
        pub entry: Option<Value>,
        #[n(6)]
        pub auth: Option<McpAuthInfo>,
    }

    pub fn parse_mcp_tool_name(tool: &str) -> Option<(&str, &str)> {
        let rest = tool.strip_prefix("mcp__")?;
        let (server, tool_name) = rest.split_once("__")?;
        if !valid_server_name(server) || tool_name.is_empty() {
            return None;
        }
        Some((server, tool_name))
    }
}
