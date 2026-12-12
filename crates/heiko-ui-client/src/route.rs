//! Portable route values shared by native and scripted window layouts.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{ContributionId, PackageId};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageAddress {
    pub package: PackageId,
    pub page: ContributionId,
    pub params: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "route", rename_all = "snake_case", deny_unknown_fields)]
pub enum Route {
    Inbox {
        done: bool,
        item: Option<String>,
    },
    Run {
        run: String,
    },
    NewRun,
    Runs,
    More,
    Compare {
        main: String,
        fork: String,
    },
    History,
    Plugins,
    Plan {
        run: String,
    },
    Setup {
        step: SetupStep,
    },
    Pair {
        step: PairStep,
    },
    PullRequest {
        run: String,
    },
    Models,
    Repositories,
    Active,
    Workspace,
    Issues {
        view: IssuesView,
        column: Option<String>,
        filters: BTreeSet<String>,
    },
    Issue {
        issue: String,
    },
    Plugin {
        address: PageAddress,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SetupStep {
    Welcome,
    Repos,
    Plugin { package: PackageId, step: String },
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairStep {
    Welcome,
    Scan,
    Address,
    Paired,
    Unreachable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum IssuesView {
    Board,
    List,
    Page { index: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    Inbox,
    Issues,
    Runs,
    More,
}
