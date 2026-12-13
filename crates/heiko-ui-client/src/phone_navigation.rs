//! Safe navigation controls for the compact window frame.

use serde::{Deserialize, Serialize};

use crate::route::Tab;

pub const DRAWER: &str = "phone-drawer";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub tab: Tab,
    pub title: String,
    pub project: Option<String>,
    pub back: bool,
    pub drawer_open: bool,
    pub attention: usize,
    pub unsent: usize,
    pub details: bool,
    pub cancellation: Option<Cancel>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cancel {
    Available,
    Pending,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Search,
    Details,
    CancelRun,
    Outbox,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub revision: String,
    pub action: Action,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let available = match action {
            Action::Search => true,
            Action::Details => self.details,
            Action::CancelRun => self.cancellation == Some(Cancel::Available),
            Action::Outbox => self.unsent > 0,
        };
        available.then(|| Binding {
            action,
            revision: self.revision.clone(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListKind {
    Runs,
    More,
}

impl ListKind {
    pub fn for_route(route: &crate::route::Route) -> Option<Self> {
        match route {
            crate::route::Route::Runs => Some(Self::Runs),
            crate::route::Route::More => Some(Self::More),
            _ => None,
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Runs => "phone-runs",
            Self::More => "phone-more",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct List {
    pub kind: ListKind,
    pub page: crate::sidebar::Sidebar,
}
