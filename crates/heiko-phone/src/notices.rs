//! The relay keeps receiving live catalogs when Android pauses Rune's frames.
//! Only the foreground shell handles taps, against its own applied catalog.

use heiko_agents::{AgentId, NAME};
use heiko_ui_plugin::{
    WaitGroup,
    Waiting,
    client_surface::canonical_digest,
    waiting::Watch,
};
use heiko_ui_rune::{RuneShellState, plugins::link_to_route};
use heiko_ui_state::{
    catalog::Catalog,
    pairing::{ClientScope, PairingUpdate},
    remote::RemoteOut,
    update::HostUpdate,
};

/// The only data that goes into an Android intent. A tap is valid for one
/// waiting item in one pairing. Android replaces the same agent's banner.
#[derive(Debug, PartialEq, Eq)]
pub struct Banner {
    pub tag: String,
    pub tap: String,
}

fn tag(scope: &ClientScope, agent: AgentId) -> String {
    canonical_digest((scope.host.as_bytes(), &scope.pairing, agent))
}

fn waiting(catalog: &Catalog) -> Option<Waiting> {
    let data = catalog.plugin_data.get(NAME)?;
    let mut waiting = heiko_agents::alert::waiting(data.get());
    waiting
        .groups
        .retain(|group| owner(catalog, group).is_some());
    Some(waiting)
}

fn owner(catalog: &Catalog, group: &WaitGroup) -> Option<AgentId> {
    let agent: AgentId = group.to.params.get("agent")?.parse().ok()?;
    catalog.owner(agent.scope())?;
    Some(agent)
}

pub enum Phase {
    Offline,
    AwaitingCatalog,
    Live,
}

/// A saved connection binds its scope before connecting. Fresh pairing
/// reports Connected before ClientScopeChanged. Neither alone can open
/// a notice. The first live catalog completes both paths.
#[derive(Default)]
pub enum Connection {
    #[default]
    Unpaired,
    AwaitingScope,
    Bound(ClientScope, Phase),
}

impl Connection {
    /// Returns true when the watch for a previous pairing must be dropped.
    pub fn update(&mut self, out: &RemoteOut) -> bool {
        use Connection::{AwaitingScope, Bound, Unpaired};
        use Phase::{AwaitingCatalog, Live, Offline};
        use RemoteOut::{ClientScopeChanged, Host, Pairing};

        match out {
            RemoteOut::ResetWorkspace
            | RemoteOut::StartPairing(_)
            | ClientScopeChanged(None)
            | Pairing(PairingUpdate::Paired(_)) => {
                *self = Unpaired;
                return true;
            }
            ClientScopeChanged(Some(scope)) => {
                let phase = match self {
                    Bound(current, _) if current == scope => return false,
                    AwaitingScope => AwaitingCatalog,
                    _ => Offline,
                };
                let rebound = matches!(self, Bound(..));
                *self = Bound(scope.clone(), phase);
                return rebound;
            }
            Pairing(PairingUpdate::Connected(_)) => match self {
                Bound(_, phase @ Offline) => *phase = AwaitingCatalog,
                Unpaired => *self = AwaitingScope,
                _ => {}
            },
            Pairing(
                PairingUpdate::Unreachable { .. }
                | PairingUpdate::Rejected { .. }
                | PairingUpdate::Reaching { .. },
            ) => match self {
                Bound(_, phase) => *phase = Offline,
                _ => *self = Unpaired,
            },
            Host(HostUpdate::Catalog(_) | HostUpdate::Snapshot(_)) => {
                if let Bound(_, phase @ AwaitingCatalog) = self {
                    *phase = Live;
                }
            }
            _ => {}
        }
        false
    }

    pub fn live(&self) -> Option<&ClientScope> {
        match self {
            Self::Bound(scope, Phase::Live) => Some(scope),
            _ => None,
        }
    }

    /// An intent is untrusted. Resolve it only to a current agent's own
    /// waiting page, never a route, action or owner supplied by the caller.
    pub fn open(&self, shell: &mut RuneShellState, tap: &str) -> bool {
        let Some(scope) = self.live() else {
            return false;
        };
        let target = shell.with_workspace(|ws| {
            let catalog = &ws.synced.catalog;
            waiting(catalog)?.groups.into_iter().find_map(|group| {
                let agent = owner(catalog, &group)?;
                let tag = tag(scope, agent);
                group
                    .items
                    .iter()
                    .any(|item| canonical_digest((&tag, &item.id)) == tap)
                    .then_some((agent, group.to))
            })
        });
        let Some((agent, link)) = target else {
            return false;
        };
        shell.select_owner(agent.scope());
        shell.navigate_workspace(link_to_route(shell, NAME, link));
        true
    }
}

#[derive(Default)]
pub struct Notices {
    connection: Connection,
    watch: Watch,
}

impl Notices {
    pub fn observe(&mut self, out: &RemoteOut) -> Vec<Banner> {
        if self.connection.update(out) {
            self.watch = Watch::default();
        }
        let catalog = match out {
            // Boot restores only a verified same-host replica, before
            // binding its scope. Seed the watch without replaying banners.
            RemoteOut::RestoreReplica(replica) => {
                if let Some(restored) = waiting(&replica.synced.catalog) {
                    self.watch.observe_with(&[(NAME, restored)], |_, _, _| {});
                }
                return Vec::new();
            }
            RemoteOut::Host(HostUpdate::Catalog(catalog)) => &**catalog,
            RemoteOut::Host(HostUpdate::Snapshot(snapshot)) => {
                &snapshot.catalog
            }
            _ => return Vec::new(),
        };
        let Some(scope) = self.connection.live() else {
            return Vec::new();
        };
        let Some(waiting) = waiting(catalog) else {
            return Vec::new();
        };
        let groups = [(NAME, waiting)];
        let mut latest = std::collections::BTreeMap::new();
        self.watch.observe_with(&groups, |_, group, item| {
            if let Some(agent) = owner(catalog, group) {
                latest.insert(agent, &item.id);
            }
        });
        latest
            .into_iter()
            .map(|(agent, id)| {
                let tag = tag(scope, agent);
                let tap = canonical_digest((&tag, id));
                Banner { tag, tap }
            })
            .collect()
    }
}

#[cfg(target_os = "android")]
impl Notices {
    pub fn deliver(&mut self, out: &RemoteOut) {
        for banner in self.observe(out) {
            if crate::android::show_notice(&banner.tag, &banner.tap).is_err() {
                log::warn!("Could not display agent notification");
            }
        }
    }
}
