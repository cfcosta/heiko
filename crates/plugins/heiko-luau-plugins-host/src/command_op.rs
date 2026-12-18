//! Typed descriptor for built-in host commands (ADR 0056, ADR 0067).
//!
//! Single source of truth for command parsing, journal-flush policy, store
//! pre-acquisition, `uses.*` capability gating, and host dispatch.

/// Which KV store a store command targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StoreScope {
    Own,
    App,
    Project,
}

/// Operation performed against a KV store session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StoreOp {
    Get,
    GetMany,
    Put,
    Delete,
    List,
    Search,
    Commit,
}

impl StoreOp {
    pub(crate) fn parse(name: &str) -> Option<Self> {
        match name {
            "get" => Some(Self::Get),
            "get_many" => Some(Self::GetMany),
            "put" => Some(Self::Put),
            "delete" => Some(Self::Delete),
            "list" => Some(Self::List),
            "search" => Some(Self::Search),
            "commit" => Some(Self::Commit),
            _ => None,
        }
    }

    pub(crate) const fn is_read(self) -> bool {
        matches!(self, Self::Get | Self::GetMany | Self::List | Self::Search)
    }
}

/// Which search index a search command targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchScope {
    Own,
    App,
    Project,
}

/// Operation performed against a Tantivy search index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchOp {
    Upsert,
    Delete,
    Clear,
    Reindex,
    Query,
}

impl SearchOp {
    pub(crate) fn parse(name: &str) -> Option<Self> {
        match name {
            "upsert" => Some(Self::Upsert),
            "delete" => Some(Self::Delete),
            "clear" => Some(Self::Clear),
            "reindex" => Some(Self::Reindex),
            "query" => Some(Self::Query),
            _ => None,
        }
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Upsert => "upsert",
            Self::Delete => "delete",
            Self::Clear => "clear",
            Self::Reindex => "reindex",
            Self::Query => "query",
        }
    }

    pub(crate) const fn is_read(self) -> bool {
        matches!(self, Self::Query)
    }
}

/// Pure local clock/duration command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimeOp {
    Local,
    Duration,
    Parse,
}

/// Parsed built-in host command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandOp {
    All,
    Decide,
    ToolCall,
    Store(StoreScope, StoreOp),
    ProjectStores,
    Search(SearchScope, SearchOp),
    Time(TimeOp),
    Http,
    SecretHas,
    SecretForget,
    ChatWake,
    Infer,
    Transcript,
    FilesRead,
    FilesWrite,
    BlobsWrite,
    Chat,
    Agents,
    BuiltIn,
}

impl CommandOp {
    pub(crate) fn parse(name: &str) -> Option<Self> {
        if let Some(op) = name.strip_prefix("store_").and_then(StoreOp::parse) {
            return Some(Self::Store(StoreScope::Own, op));
        }
        if let Some(op) =
            name.strip_prefix("app_store_").and_then(StoreOp::parse)
        {
            return Some(Self::Store(StoreScope::App, op));
        }
        if let Some(op) =
            name.strip_prefix("project_store_").and_then(StoreOp::parse)
        {
            return Some(Self::Store(StoreScope::Project, op));
        }
        if let Some(op) = name.strip_prefix("search_").and_then(SearchOp::parse)
        {
            return Some(Self::Search(SearchScope::Own, op));
        }
        if let Some(op) =
            name.strip_prefix("app_search_").and_then(SearchOp::parse)
        {
            return Some(Self::Search(SearchScope::App, op));
        }
        if let Some(op) = name
            .strip_prefix("project_search_")
            .and_then(SearchOp::parse)
        {
            return Some(Self::Search(SearchScope::Project, op));
        }
        if crate::agents_bridge::handles(name) {
            return Some(Self::Agents);
        }
        match name {
            "all" => Some(Self::All),
            "decide" => Some(Self::Decide),
            "tool_call" => Some(Self::ToolCall),
            "project_stores" => Some(Self::ProjectStores),
            "chat_wake" => Some(Self::ChatWake),
            "http" => Some(Self::Http),
            "secret_has" => Some(Self::SecretHas),
            "secret_forget" => Some(Self::SecretForget),
            "time_local" => Some(Self::Time(TimeOp::Local)),
            "time_duration" => Some(Self::Time(TimeOp::Duration)),
            "time_parse" => Some(Self::Time(TimeOp::Parse)),
            "infer" | "infer_turn" => Some(Self::Infer),
            "transcript" => Some(Self::Transcript),
            "chat_start" | "chat_steer" => Some(Self::Chat),
            "allow" | "ask" | "answer" | "interface" => Some(Self::BuiltIn),
            n if n == crate::desktop::NOTICE => Some(Self::BuiltIn),
            "files_read" | "files_list" | "files_count" | "files_image"
            | "files_frontmatter" | "files_roots" | "files_remote"
            | "files_repository" | "files_repositories" => {
                Some(Self::FilesRead)
            }
            "files_write" | "files_remove" | "files_rename" | "files_mkdir" => {
                Some(Self::FilesWrite)
            }
            "blobs_put" | "blobs_save" => Some(Self::BlobsWrite),
            _ => None,
        }
    }

    /// Whether awaiting this command should flush the durable replay journal
    /// (ADR 0056). Pure local reads skip the SQLite flush unless a later
    /// durable/external command suspends the hook.
    pub(crate) const fn needs_journal(self) -> bool {
        match self {
            Self::FilesRead
            | Self::ProjectStores
            | Self::Transcript
            | Self::Time(_)
            | Self::SecretHas => false,
            Self::Store(_, op) => !op.is_read(),
            Self::Search(_, op) => !op.is_read(),
            Self::All
            | Self::Decide
            | Self::ToolCall
            | Self::Http
            | Self::SecretForget
            | Self::ChatWake
            | Self::Infer
            | Self::FilesWrite
            | Self::BlobsWrite
            | Self::Chat
            | Self::Agents
            | Self::BuiltIn => true,
        }
    }

    /// Which KV store session, if any, must be pre-acquired for this command.
    pub(crate) const fn store_scope(self) -> Option<StoreScope> {
        match self {
            Self::Store(scope, _) => Some(scope),
            _ => None,
        }
    }

    /// The `uses.*` declaration field that grants this command.
    pub(crate) const fn uses_field(self) -> &'static str {
        match self {
            Self::Infer => "uses.infer",
            Self::Decide => "uses.decide",
            Self::Transcript => "uses.transcript",
            Self::Chat
            | Self::ChatWake
            | Self::ProjectStores
            | Self::Store(StoreScope::Project, _) => "uses.chats",
            Self::Agents => "uses.agents",
            Self::FilesWrite => "uses.writes",
            Self::FilesRead | Self::BlobsWrite => "uses.files",
            Self::Store(StoreScope::Own | StoreScope::App, _) => "uses.store",
            Self::Search(_, _) => "uses.search",
            Self::Http => "uses.network",
            Self::SecretHas | Self::SecretForget => "uses.secrets",
            Self::ToolCall | Self::All | Self::Time(_) | Self::BuiltIn => {
                "uses.tools"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pure_reads_skip_journal_and_mutations_flush() {
        for op in [
            "files_read",
            "files_list",
            "files_roots",
            "store_get",
            "store_get_many",
            "store_list",
            "store_search",
            "app_store_get",
            "project_store_list",
            "project_stores",
            "search_query",
            "app_search_query",
            "project_search_query",
            "transcript",
            "time_local",
            "time_duration",
            "time_parse",
            "secret_has",
        ] {
            let parsed = CommandOp::parse(op)
                .unwrap_or_else(|| panic!("expected `{op}` to parse"));
            assert!(!parsed.needs_journal(), "`{op}` should skip journal");
        }
        for op in [
            "store_put",
            "store_delete",
            "store_commit",
            "app_store_put",
            "project_store_commit",
            "search_upsert",
            "search_delete",
            "search_clear",
            "search_reindex",
            "files_write",
            "files_remove",
            "blobs_put",
            "http",
            "secret_forget",
            "infer",
            "decide",
            "tool_call",
            "chat_start",
            "chat_wake",
            "agents_notify",
        ] {
            let parsed = CommandOp::parse(op)
                .unwrap_or_else(|| panic!("expected `{op}` to parse"));
            assert!(parsed.needs_journal(), "`{op}` should flush journal");
        }
    }

    #[test]
    fn store_scopes_match_prefixes() {
        assert_eq!(
            CommandOp::parse("store_get").and_then(CommandOp::store_scope),
            Some(StoreScope::Own)
        );
        assert_eq!(
            CommandOp::parse("app_store_commit")
                .and_then(CommandOp::store_scope),
            Some(StoreScope::App)
        );
        assert_eq!(
            CommandOp::parse("project_store_put")
                .and_then(CommandOp::store_scope),
            Some(StoreScope::Project)
        );
        assert_eq!(
            CommandOp::parse("project_stores").and_then(CommandOp::store_scope),
            None
        );
    }
}
