//! Typed descriptor for built-in host commands (ADR 0056, ADR 0067).
//!
//! Single source of truth for command parsing, journal-flush policy, store
//! pre-acquisition, `uses.*` capability gating, and host dispatch.

/// A package can use its current scope, the app or an explicit owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DataScope {
    Current,
    App,
    Owner,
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
    Store(DataScope, StoreOp),
    StoreOwners,
    Search(DataScope, SearchOp),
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
        let (scope, operation) = match name.split_once('_') {
            Some(("app", rest)) => (DataScope::App, rest),
            Some(("owner", rest)) => (DataScope::Owner, rest),
            _ => (DataScope::Current, name),
        };
        if let Some(op) = operation.strip_prefix("store_") {
            return StoreOp::parse(op).map(|op| Self::Store(scope, op));
        }
        if let Some(op) = operation.strip_prefix("search_") {
            return SearchOp::parse(op).map(|op| Self::Search(scope, op));
        }
        if crate::agents_bridge::handles(name) {
            return Some(Self::Agents);
        }
        match name {
            "all" => Some(Self::All),
            "decide" => Some(Self::Decide),
            "tool_call" => Some(Self::ToolCall),
            "owner_stores" => Some(Self::StoreOwners),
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
            | "files_frontmatter" | "files_roots" | "files_remote" => {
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
            | Self::StoreOwners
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

    /// The `uses.*` declaration field that grants this command.
    pub(crate) const fn uses_field(self) -> &'static str {
        match self {
            Self::Infer => "uses.infer",
            Self::Decide => "uses.decide",
            Self::Transcript => "uses.transcript",
            Self::Chat | Self::ChatWake => "uses.chats",
            Self::Agents => "uses.agents",
            Self::FilesWrite => "uses.writes",
            Self::FilesRead | Self::BlobsWrite => "uses.files",
            Self::StoreOwners | Self::Store(_, _) => "uses.store",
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
            "owner_store_list",
            "owner_stores",
            "search_query",
            "app_search_query",
            "owner_search_query",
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
            "owner_store_commit",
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
    fn data_commands_accept_exactly_one_scope() {
        use DataScope::*;
        for (name, op) in [
            ("store_get", CommandOp::Store(Current, StoreOp::Get)),
            ("app_store_commit", CommandOp::Store(App, StoreOp::Commit)),
            ("owner_store_put", CommandOp::Store(Owner, StoreOp::Put)),
            ("owner_stores", CommandOp::StoreOwners),
            ("search_clear", CommandOp::Search(Current, SearchOp::Clear)),
            (
                "app_search_delete",
                CommandOp::Search(App, SearchOp::Delete),
            ),
            (
                "owner_search_query",
                CommandOp::Search(Owner, SearchOp::Query),
            ),
        ] {
            assert_eq!(CommandOp::parse(name), Some(op));
        }
        for invalid in [
            "owner_app_store_get",
            "app_owner_search_query",
            "app_owner_stores",
            "app_chat_start",
            "owner_http",
            "owner_store_",
            "search_get",
        ] {
            assert_eq!(CommandOp::parse(invalid), None, "{invalid}");
        }
    }
}
