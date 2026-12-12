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
            $($variant:ident = $value:literal $({
                $($field:ident: $ty:ident $(<$($arg:ident),+>)?),* $(,)?
            })?),* $(,)?
        }
    ) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        $(#[$attribute])*
        #[serde(tag = $tag, deny_unknown_fields)]
        pub enum $name {
            $(
                #[serde(rename = $value)]
                $variant $({
                    $( $field: $ty $(<$($arg),+>)?, )*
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
    ($name:ident { $($variant:ident = $value:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum $name {
            $(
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
        $($field:ident: $ty:ident $(<$($arg:ident),+>)?),+ $(,)?
    }) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            $(pub $field: $ty $(<$($arg),+>)?,)+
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
    package: PackageId,
    page: ContributionId,
    params: BTreeMap<String, String>,
});

tagged!(Route, "route" {
    Inbox = "inbox" { done: bool, item: Option<String> },
    Run = "run" { run: String },
    NewRun = "new_run",
    Runs = "runs",
    More = "more",
    Compare = "compare" { main: String, fork: String },
    History = "history",
    Plugins = "plugins",
    Plan = "plan" { run: String },
    Setup = "setup" { step: SetupStep },
    Pair = "pair" { step: PairStep },
    PullRequest = "pull_request" { run: String },
    Models = "models",
    Repositories = "repositories",
    Active = "active",
    Workspace = "workspace",
    Issues = "issues" { view: IssuesView, column: Option<String>, filters: BTreeSet<String> },
    Issue = "issue" { issue: String },
    Plugin = "plugin" { address: PageAddress },
});

tagged!(SetupStep, "kind" {
    Welcome = "welcome",
    Repos = "repos",
    Plugin = "plugin" { package: PackageId, step: String },
    Ready = "ready",
});

choice!(PairStep {
    Welcome = "welcome",
    Scan = "scan",
    Address = "address",
    Paired = "paired",
    Unreachable = "unreachable",
});

tagged!(
    #[derive(Copy)]
    IssuesView, "kind" {
        Board = "board",
        List = "list",
        Page = "page" { index: usize },
    }
);

choice!(Tab {
    Inbox = "inbox",
    Issues = "issues",
    Runs = "runs",
    More = "more",
});

pub const LUAU_TYPES: &[&str] = &[
    PageAddress::LUAU,
    SetupStep::LUAU,
    PairStep::LUAU,
    IssuesView::LUAU,
    Tab::LUAU,
    Route::LUAU,
];
