//! Parse the active team page once for rendering and action routing.
//! The trusted key editor uses the same selection as the plugin.

use serde::{Deserialize, Serialize};

use super::{AgentId, NAME};
use crate::{
    OwnerId,
    client_surface::{ClientSurfaceHost, SurfaceRoute},
};

pub const OVERVIEW: &str = "agents";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentPlacement {
    InspectorPreview,
    FullPage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentSection {
    Wakes,
    Keys,
}

impl AgentSection {
    fn as_str(self) -> &'static str {
        match self {
            Self::Wakes => "wakes",
            Self::Keys => "keys",
        }
    }

    pub fn link(self, agent: AgentId) -> crate::Link {
        crate::Link::page(OVERVIEW)
            .param("owner", agent.scope().to_string())
            .param("section", self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentPage {
    Overview {
        notices: OwnerId,
    },
    Inbox(OwnerId),
    Panel(AgentId),
    Section {
        agent: AgentId,
        section: AgentSection,
    },
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Params {
    Section {
        owner: OwnerId,
        section: AgentSection,
    },
    Overview {
        agent: Option<AgentId>,
    },
}

impl AgentPage {
    pub fn current(host: &dyn ClientSurfaceHost) -> Option<Self> {
        if host.plugin_scope_denied(NAME) {
            return None;
        }
        let owner = || host.active_owner_data(NAME).0;
        Some(match host.route() {
            SurfaceRoute::Inbox { done: false } => Self::Inbox(owner()),
            SurfaceRoute::Run(run) => {
                let active = owner();
                if host.open_run_owner(&run)? != active {
                    return None;
                }
                Self::Panel(active.agent()?)
            }
            SurfaceRoute::Plugin {
                plugin,
                page,
                params,
            } if plugin == NAME && page == OVERVIEW => {
                match Params::deserialize(serde::de::value::MapDeserializer::<
                    _,
                    serde::de::value::Error,
                >::new(
                    params.into_iter()
                ))
                .ok()?
                {
                    Params::Section {
                        owner: target,
                        section,
                    } if owner() == target => Self::Section {
                        agent: target.agent()?,
                        section,
                    },
                    Params::Overview { agent } => Self::Overview {
                        notices: agent
                            .map_or(OwnerId::Personal, OwnerId::Agent),
                    },
                    _ => return None,
                }
            }
            _ => return None,
        })
    }

    pub fn section(
        self,
        expected: AgentSection,
    ) -> Option<(AgentPlacement, AgentId)> {
        match self {
            Self::Panel(agent) => {
                Some((AgentPlacement::InspectorPreview, agent))
            }
            Self::Section { agent, section } if section == expected => {
                Some((AgentPlacement::FullPage, agent))
            }
            _ => None,
        }
    }

    pub fn notice_scope(self) -> Option<OwnerId> {
        match self {
            Self::Inbox(owner) | Self::Overview { notices: owner } => {
                Some(owner)
            }
            Self::Panel(agent) => Some(agent.scope()),
            Self::Section { .. } => None,
        }
    }
}
