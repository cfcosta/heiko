//! The open tabs (ADR 0093). A tab is a thing with the session that works
//! on it: an app or a run. The tabs hold ids only; what a tab shows comes
//! from the catalog and the runs.
//!
//! No tab is marked as the one on show. That is the tab of the open
//! screen, so the two can never disagree.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use serde::{Deserialize, Serialize};

use crate::route::Route;

/// Where the open tabs are kept in the interface's saved state.
pub const TABS: &str = "heiko-tabs";
/// The computer's own tabs. A phone keeps none.
pub const DESKTOP: &str = "desktop";
/// Opening one more closes the first one that is not on show.
pub const MAX_TABS: usize = 32;

/// What a tab is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Thing {
    /// A plugin's page that an agent's workspace lists as its app.
    App {
        plugin: String,
        page: String,
        params: BTreeMap<String, String>,
    },
    Run {
        run: String,
    },
}

impl Thing {
    /// What the screen `route` would be a tab of. Only the plugin knows
    /// whether a page is an app.
    pub fn of(route: &Route) -> Option<Self> {
        match route {
            Route::Run(run) | Route::PullRequest(run) => Some(Self::Run {
                run: run.0.to_string(),
            }),
            Route::Plugin {
                plugin,
                page,
                params,
            } => Some(Self::App {
                plugin: plugin.clone(),
                page: page.clone(),
                params: params.clone(),
            }),
            _ => None,
        }
    }

    pub fn route(&self) -> Route {
        match self {
            Self::App {
                plugin,
                page,
                params,
            } => Route::Plugin {
                plugin: plugin.clone(),
                page: page.clone(),
                params: params.clone(),
            },
            Self::Run { run } => Route::Run(RunId(run.as_str().into())),
        }
    }
}

/// The open tabs in their order, each thing once.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Tabs(Vec<Thing>);

impl Tabs {
    /// Reads saved tabs. A value written by hand can hold anything, so
    /// what is not a tab, is there twice or is too much is left out.
    pub fn read(saved: Option<&serde_json::Value>) -> Self {
        let mut tabs = Self::default();
        for value in saved.and_then(|v| v.as_array()).into_iter().flatten() {
            if tabs.0.len() < MAX_TABS
                && let Ok(thing) = Thing::deserialize(value)
                && !tabs.0.contains(&thing)
            {
                tabs.0.push(thing);
            }
        }
        tabs
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &Thing> {
        self.0.iter()
    }

    pub fn contains(&self, thing: &Thing) -> bool {
        self.0.contains(thing)
    }

    /// Opens `thing` after the tab `beside`, or last. A thing that has a
    /// tab keeps it where it is.
    pub fn open(&mut self, thing: Thing, beside: Option<&Thing>) {
        if self.0.contains(&thing) {
            return;
        }
        if self.0.len() >= MAX_TABS
            && let Some(first) =
                self.0.iter().position(|tab| Some(tab) != beside)
        {
            self.0.remove(first);
        }
        let at = beside
            .and_then(|beside| self.0.iter().position(|tab| tab == beside))
            .map_or(self.0.len(), |at| at + 1);
        self.0.insert(at, thing);
    }

    /// Closes `thing` and says which tab takes its place: the nearest one
    /// after it, or before it when none follows, that `exists`.
    pub fn close(
        &mut self,
        thing: &Thing,
        exists: impl Fn(&Thing) -> bool,
    ) -> Option<Thing> {
        let at = self.0.iter().position(|tab| tab == thing)?;
        self.0.remove(at);
        let (before, after) = self.0.split_at(at);
        after
            .iter()
            .chain(before.iter().rev())
            .find(|tab| exists(tab))
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    fn run(id: &str) -> Thing {
        Thing::Run { run: id.into() }
    }

    fn tabs(ids: &[&str]) -> Tabs {
        Tabs(ids.iter().map(|id| run(id)).collect())
    }

    #[test]
    fn a_tab_opens_beside_the_one_on_show() {
        let mut open = tabs(&["a", "b"]);
        open.open(run("c"), Some(&run("a")));
        assert_eq!(open, tabs(&["a", "c", "b"]));
    }

    #[test]
    fn closing_the_last_tab_shows_the_one_before_it() {
        let mut open = tabs(&["a", "b", "c"]);
        assert_eq!(open.close(&run("c"), |_| true), Some(run("b")));
        assert_eq!(open.close(&run("a"), |_| true), Some(run("b")));
        assert_eq!(open.close(&run("b"), |_| true), None);
    }

    #[test]
    fn a_tab_whose_thing_is_gone_never_takes_the_place_of_a_closed_one() {
        let mut open = tabs(&["a", "b", "gone"]);
        let next = open.close(&run("b"), |tab| tab != &run("gone"));
        assert_eq!(next, Some(run("a")));
        assert_eq!(open.close(&run("a"), |tab| tab != &run("gone")), None);
    }

    #[test]
    fn a_full_strip_keeps_the_tab_on_show() {
        let ids: Vec<_> = (0..MAX_TABS).map(|n| n.to_string()).collect();
        let ids: Vec<_> = ids.iter().map(String::as_str).collect();
        let mut open = tabs(&ids);
        open.open(run("new"), Some(&run("0")));
        assert_eq!(open.0.len(), MAX_TABS);
        assert_eq!(open.0[..2], [run("0"), run("new")]);
        assert!(!open.contains(&run("1")));
    }

    #[test]
    fn what_is_not_a_tab_is_left_out_of_saved_tabs() {
        let saved = serde_json::json!([
            {"kind": "run", "run": "a"}, 7, {"kind": "window"},
            {"kind": "run", "run": "a"},
        ]);
        assert_eq!(Tabs::read(Some(&saved)), tabs(&["a"]));
        assert_eq!(Tabs::read(None), Tabs::default());
        assert_eq!(Tabs::read(Some(&"tabs".into())), Tabs::default());
    }

    /// Any opening and closing keeps each thing once, within the limit,
    /// moves no other tab, and survives being saved.
    #[hegel::test(test_cases = 200)]
    fn tabs_stay_ordered_and_unique(tc: TestCase) {
        let id = || gs::integers::<usize>().max_value(MAX_TABS + 6);
        let mut open = Tabs::default();
        let steps = tc.draw(gs::integers::<usize>().max_value(80));
        for _ in 0..steps {
            let before = open.0.clone();
            let thing = run(&tc.draw(id()).to_string());
            if tc.draw(gs::integers::<u8>().max_value(3)) == 0 {
                let next = open.close(&thing, |_| true);
                assert!(!open.contains(&thing));
                assert_eq!(
                    next.is_some(),
                    before.contains(&thing) && !open.0.is_empty()
                );
                assert!(next.is_none_or(|next| open.contains(&next)));
            } else {
                let beside = run(&tc.draw(id()).to_string());
                open.open(thing.clone(), Some(&beside));
                assert!(open.contains(&thing));
                assert_eq!(
                    open.contains(&beside),
                    before.contains(&beside) || beside == thing
                );
            }
            let kept = |of: &[Thing], other: &[Thing]| -> Vec<Thing> {
                of.iter().filter(|t| other.contains(t)).cloned().collect()
            };
            assert_eq!(kept(&before, &open.0), kept(&open.0, &before));
            assert!(open.0.len() <= MAX_TABS);
            let saved = serde_json::to_value(&open).unwrap();
            assert_eq!(Tabs::read(Some(&saved)), open);
        }
    }
}
