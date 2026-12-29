//! Portable route values shared by native and scripted window layouts.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{ContributionId, PackageId};

macro_rules! luau_type {
    (String) => {
        "string"
    };
    (PackageId) => {
        "string"
    };
    (ContributionId) => {
        "string"
    };
    (bool) => {
        "boolean"
    };
    (usize) => {
        "number"
    };
    (Option<$inner:ident>) => {
        concat!(luau_type!($inner), "?")
    };
    (BTreeMap<$key:ident, $value:ident>) => {
        concat!(
            "{ read [",
            luau_type!($key),
            "]: ",
            luau_type!($value),
            " }"
        )
    };
    (BTreeSet<$value:ident>) => {
        concat!("{ read [number]: ", luau_type!($value), " }")
    };
    ($named:ident) => {
        stringify!($named)
    };
}

// Each wire tag and field also defines the strict client's readonly shape.
macro_rules! tagged {
    (
        $(#[$attribute:meta])* $name:ident, $tag:literal {
            $($vidx:literal => $variant:ident = $value:literal $({
                $($fidx:literal => $field:ident: $ty:ident $(<$($arg:ident),+>)?),* $(,)?
            })?),* $(,)?
        }
    ) => {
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
        $(#[$attribute])*
        #[serde(tag = $tag, deny_unknown_fields)]
        pub enum $name {
            $(
                #[n($vidx)]
                #[serde(rename = $value)]
                $variant $({
                    $( #[n($fidx)] $field: $ty $(<$($arg),+>)?, )*
                })?,
            )*
        }

        impl $name {
            const LUAU: &str = concat!(
                "export type ", stringify!($name), " =\n",
                $(
                    "    | { read ", $tag, ": \"", $value, "\"",
                    $($( ", read ", stringify!($field), ": ", luau_type!($ty $(<$($arg),+>)?), )*)?
                    " }\n",
                )*
            );
        }
    };
}

macro_rules! choice {
    ($name:ident { $($idx:literal => $variant:ident = $value:literal),+ $(,)? }) => {
        #[derive(
            Debug,
            Clone,
            Copy,
            PartialEq,
            Eq,
            Serialize,
            Deserialize,
            minicbor::Encode,
            minicbor::Decode,
        )]
        pub enum $name {
            $(
                #[n($idx)]
                #[serde(rename = $value)]
                $variant,
            )+
        }

        impl $name {
            const LUAU: &str = concat!(
                "export type ", stringify!($name), " =\n",
                $(
                    "    | \"", $value, "\"\n",
                )+
            );
        }
    };
}

macro_rules! record {
    ($name:ident {
        $($idx:literal => $field:ident: $ty:ident $(<$($arg:ident),+>)?),+ $(,)?
    }) => {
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
        #[serde(deny_unknown_fields)]
        pub struct $name {
            $(#[n($idx)] pub $field: $ty $(<$($arg),+>)?,)+
        }

        impl $name {
            const LUAU: &str = concat!(
                "export type ", stringify!($name), " = {\n",
                $(
                    "    read ", stringify!($field), ": ", luau_type!($ty $(<$($arg),+>)?), ",\n",
                )+
                "}\n",
            );
        }
    };
}

record!(PageAddress {
    0 => package: PackageId,
    1 => page: ContributionId,
    2 => params: BTreeMap<String, String>,
});

tagged!(
    #[derive(Hash)]
    InboxSelection, "kind" {
        0 => Run = "run" { 0 => id: String },
        1 => Notice = "notice" { 0 => provider: String, 1 => id: String },
    }
);

impl InboxSelection {
    pub fn run(id: impl ToString) -> Self {
        Self::Run { id: id.to_string() }
    }
    pub fn notice(provider: &str, id: &str) -> Self {
        Self::Notice {
            provider: provider.into(),
            id: id.into(),
        }
    }
}

tagged!(Route, "route" {
    0 => Inbox = "inbox" { 0 => done: bool, 1 => item: Option<InboxSelection> },
    1 => Run = "run" { 0 => run: String },
    2 => NewRun = "new_run",
    3 => Conversations = "conversations",
    4 => More = "more",
    7 => Plugins = "plugins",
    8 => Setup = "setup" { 0 => step: SetupStep },
    9 => Pair = "pair" { 0 => step: PairStep },
    10 => PullRequest = "pull_request" { 0 => run: String },
    11 => Models = "models",
    12 => Repositories = "repositories",
    13 => Active = "active",
    15 => Issues = "issues" { 0 => view: IssuesView, 1 => column: Option<String>, 2 => filters: BTreeSet<String> },
    16 => Issue = "issue" { 0 => issue: String },
    17 => Plugin = "plugin" { 0 => address: PageAddress },
    18 => Accounts = "accounts",
});

tagged!(SetupStep, "kind" {
    0 => Welcome = "welcome",
    1 => Repos = "repos",
    2 => Plugin = "plugin" { 0 => package: PackageId, 1 => step: String },
    3 => Cloning = "cloning",
});

choice!(PairStep {
    0 => Welcome = "welcome",
    1 => Scan = "scan",
    2 => Address = "address",
    3 => Paired = "paired",
    4 => Unreachable = "unreachable",
});

choice!(IssuesView {
    0 => Board = "board",
    1 => List = "list",
});

choice!(Tab {
    0 => Inbox = "inbox",
    1 => Issues = "issues",
    2 => Chats = "chats",
    3 => More = "more",
});

impl Tab {
    pub const ALL: [Self; 4] =
        [Self::Inbox, Self::Issues, Self::Chats, Self::More];
}

pub const LUAU_TYPES: &[&str] = &[
    PageAddress::LUAU,
    SetupStep::LUAU,
    PairStep::LUAU,
    IssuesView::LUAU,
    Tab::LUAU,
    InboxSelection::LUAU,
    Route::LUAU,
];
