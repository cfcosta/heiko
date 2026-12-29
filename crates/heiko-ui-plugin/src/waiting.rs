//! When the person hears of what waits on them while they are away (ADR
//! 0037): plugins list it at [`crate::points::WAITING`], and [`Watch`]
//! decides when a notice is due, for the computer's window and the
//! phone's alike.

use std::collections::{BTreeMap, BTreeSet};

use crate::{Link, WaitGroup, WaitItem, Waiting};

/// A notice and the plugin page to open when the person clicks it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub plugin: String,
    pub to: Link,
    pub title: String,
    pub body: String,
}

/// Decides when to tell: once for each thing that starts waiting. A
/// group seen for the first time, as heiko starts, tells once of all it
/// has waiting, in its `away` words: it was left while no one was told.
/// A thing that no longer waits is forgotten, so it tells again if it
/// waits again; so is a group no longer listed.
#[derive(Debug, Default)]
pub struct Watch {
    /// What each plugin's group had waiting when last seen.
    seen: BTreeMap<(String, Link), BTreeSet<String>>,
}

impl Watch {
    /// Takes in what waits now, by plugin, and says what is new since it
    /// was last seen.
    pub fn observe(&mut self, waiting: &[(&str, Waiting)]) -> Vec<Alert> {
        let mut alerts = Vec::new();
        self.observe_with(waiting, |plugin, group, item| {
            alerts.push(Alert {
                plugin: plugin.to_owned(),
                to: group.to.clone(),
                title: item.title.clone(),
                body: item.body.clone(),
            });
        });
        alerts
    }

    /// Visit only the new items. A client can use the original identities
    /// to route a tap without copying private text into a notification.
    pub fn observe_with<'a>(
        &mut self,
        waiting: &'a [(&str, Waiting)],
        mut emit: impl FnMut(&str, &'a WaitGroup, &'a WaitItem),
    ) {
        let mut seen = BTreeMap::new();
        for (plugin, waiting) in waiting {
            for group in &waiting.groups {
                let key = ((*plugin).to_owned(), group.to.clone());
                match self.seen.get(&key) {
                    Some(before) => {
                        for item in &group.items {
                            if !before.contains(&item.id) {
                                emit(plugin, group, item);
                            }
                        }
                    }
                    None => {
                        if let Some(item) = &group.away {
                            emit(plugin, group, item);
                        }
                    }
                }
                let ids = group.items.iter().map(|item| item.id.clone());
                seen.insert(key, ids.collect());
            }
        }
        self.seen = seen;
    }
}
