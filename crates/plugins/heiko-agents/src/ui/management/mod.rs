//! A page has one owner selection, shared by its projected controls and
//! every callback. The native key editor uses the same selection.
mod notices;
mod overview;
mod wakes;

use std::collections::BTreeMap;

use heiko_ui_plugin::{
    agents::{
        management::{AgentPage, AgentPlacement, AgentSection},
        settings_link,
    },
    client_surface::{
        ActionResult,
        ClientActionHost,
        ClientSurface,
        ClientSurfaceExt,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        OperationId,
        submission::{Reply, Submission},
    },
};
use notices::{AgentNoticeRow, NoticeTarget};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use wakes::Timer;

use super::{NEW, OVERVIEW};
use crate::{AgentAction, AgentId, Allowance, DeliveryControl, NAME, Overview};

pub(super) struct Management;
const KEY: &str = "agents";

#[derive(Serialize)]
#[serde(tag = "page", rename_all = "snake_case")]
enum View<'a> {
    Notices {
        notices: Vec<AgentNoticeRow<'a>>,
    },
    Overview {
        overview: overview::AgentsOverviewState,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        notices: Vec<AgentNoticeRow<'a>>,
    },
    Panel {
        panel: Box<overview::AgentPanelState>,
        wakes: wakes::AgentWakesState,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        notices: Vec<AgentNoticeRow<'a>>,
    },
    Wakes {
        wakes: wakes::AgentWakesState,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    AgentsOverviewOpenChat {
        id: AgentId,
    },
    AgentsOverviewOpenSettings {
        id: AgentId,
    },
    AgentsOverviewNewAgent {},
    AgentsAllowMore {
        agent: AgentId,
        expected: Allowance,
    },
    AgentPanelDelivery {
        agent: AgentId,
        delivery: DeliveryControl,
    },
    AgentSectionOpen {
        agent: AgentId,
        section: AgentSection,
    },
    AgentSectionBack {
        agent: AgentId,
        section: AgentSection,
    },
    AgentNotice {
        target: NoticeTarget,
        reply: notices::Response,
    },
    AgentTimer {
        target: Timer,
        action: wakes::Action,
    },
}

#[derive(
    Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord,
)]
enum Target {
    Timer(Timer),
    Notice(NoticeTarget),
}

impl Target {
    fn input(self) -> Option<String> {
        match self {
            Target::Timer(_) => None,
            Target::Notice(target) => Some(target.input_key()),
        }
    }
}

type Requests = BTreeMap<Target, Submission>;

// Local UI is JSON. A sequence of pairs preserves both typed parts of a
// control's address without inventing a string representation for map keys.
mod requests {
    use serde::{Deserialize, Deserializer, Serializer};

    use super::{Requests, Submission, Target};

    pub(super) fn serialize<S: Serializer>(
        requests: &Requests,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(requests)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Requests, D::Error> {
        Vec::<(Target, Submission)>::deserialize(deserializer)
            .map(|pairs| pairs.into_iter().collect())
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Controls {
    confirmation: wakes::Confirmation,
    #[serde(with = "requests")]
    requests: Requests,
}

impl Controls {
    fn begin(
        &mut self,
        host: &dyn ClientSurfaceHost,
        target: Target,
    ) -> Option<OperationId> {
        let draft =
            target.input().and_then(|key| host.plugin_input_draft(&key));
        self.requests
            .entry(target)
            .or_default()
            .begin(NAME, Ok(()), draft)
            .map(|(request, ())| request)
    }

    fn apply(
        &mut self,
        host: &mut dyn ClientActionHost,
        data: &Overview,
        page: AgentPage,
        command: Command,
    ) {
        use AgentPage::{Overview, Panel, Section};
        use Command::*;
        let link = match (page, command) {
            (Overview { .. }, AgentsOverviewNewAgent {}) => {
                heiko_ui_plugin::Link::page(NEW)
            }
            (Overview { .. }, AgentsOverviewOpenSettings { id })
                if data.owner(id.scope()).is_some() =>
            {
                settings_link(id)
            }
            (Overview { .. }, AgentsOverviewOpenChat { id }) => {
                let Some(agent) = data.owner(id.scope()) else {
                    return;
                };
                if let Some(chat) = overview::chat(host, agent) {
                    host.navigate_run(chat);
                } else {
                    host.emit_plugin_act(
                        NAME,
                        json!(AgentAction::Chat.for_agent(id)),
                    );
                }
                return;
            }
            (
                Overview { .. } | Panel(_),
                AgentsAllowMore { agent, expected },
            ) if !matches!(page,Panel(id) if id != agent)
                && data
                    .owner(agent.scope())
                    .and_then(crate::Agent::extension)
                    == Some(expected) =>
            {
                host.emit_plugin_act(
                    NAME,
                    json!(AgentAction::AllowMore(expected).for_agent(agent)),
                );
                return;
            }
            (Panel(id), AgentPanelDelivery { agent, delivery })
                if id == agent
                    && data.owner(id.scope()).is_some_and(|a| {
                        a.status.delivery_control() == delivery
                    }) =>
            {
                host.emit_plugin_act(
                    NAME,
                    json!(AgentAction::Delivery(delivery).for_agent(id)),
                );
                return;
            }
            (Panel(id), AgentSectionOpen { agent, section })
                if id == agent && data.owner(id.scope()).is_some() =>
            {
                section.link(id)
            }
            (
                Section {
                    agent: id,
                    section: current,
                },
                AgentSectionBack { agent, section },
            ) if id == agent
                && current == section
                && data.owner(id.scope()).is_some() =>
            {
                if host.can_go_back() {
                    self.confirmation.clear();
                    host.go_back();
                    return;
                }
                heiko_ui_plugin::Link::page(OVERVIEW)
            }
            (_, AgentNotice { target, reply }) => {
                target.respond(host, self, data, page, reply);
                return;
            }
            (_, AgentTimer { target, action }) => {
                return self.timer(host, data, page, target, action);
            }
            _ => return,
        };
        self.confirmation.clear();
        host.navigate_plugin(NAME, &link.page, link.params);
    }

    fn finish(
        &mut self,
        host: &mut dyn ClientActionHost,
        event: &ActionResult<'_>,
    ) -> bool {
        let Some((&target, submission)) = self
            .requests
            .iter_mut()
            .find(|(_, save)| save.request() == Some(event.request))
        else {
            return false;
        };
        let key = target.input();
        let reply = submission.finish(event, || {
            key.as_deref().and_then(|key| host.plugin_input_draft(key))
        });
        if let (Reply::Clear(_), Some(key)) = (reply, key) {
            host.remove_plugin_input(&key);
        }
        if submission.error().is_none() {
            self.requests.remove(&target);
        }
        true
    }

    fn store(&self, host: &mut dyn ClientActionHost) {
        if self.requests.is_empty() && self.confirmation.idle() {
            host.local_ui_remove(NAME, KEY);
        } else {
            host.save_local_ui(NAME, KEY, self);
        }
    }
}

impl ClientSurface for Management {
    fn key(&self) -> &'static str {
        KEY
    }
    fn dedicated_plugin_route(&self) -> bool {
        true
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let page = AgentPage::current(host)?;
        let catalog = host.catalog_plugin_data(NAME).unwrap_or_default();
        let data = catalog.get::<Overview>();
        let controls: Controls = host.local_ui(NAME, KEY);
        let mut slots = Vec::new();
        let notices = controls.notices(host, data, page, &mut slots);
        let view = match page {
            AgentPage::Overview { .. } => View::Overview {
                overview: overview::overview(host, data),
                notices,
            },
            AgentPage::Workspace(_) if !notices.is_empty() => {
                View::Notices { notices }
            }
            AgentPage::Panel(id) => {
                let agent = data.owner(id.scope())?;
                View::Panel {
                    panel: Box::new(overview::panel(agent)),
                    wakes: wakes::capture(
                        host,
                        agent,
                        AgentPlacement::InspectorPreview,
                        &controls,
                    ),
                    notices,
                }
            }
            AgentPage::Section {
                agent,
                section: AgentSection::Wakes,
            } => View::Wakes {
                wakes: wakes::capture(
                    host,
                    data.owner(agent.scope())?,
                    AgentPlacement::FullPage,
                    &controls,
                ),
            },
            _ => return None,
        };
        Some(ClientSurfaceOutput::with_slots(json!(view), slots))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if !kind.starts_with("agent_") && !kind.starts_with("agents_") {
            return false;
        }
        let Ok(command) = Command::deserialize(payload) else {
            return false;
        };
        if let Some(page) = AgentPage::current(host) {
            let catalog = host.catalog_plugin_data(NAME).unwrap_or_default();
            let mut controls: Controls = host.local_ui(NAME, KEY);
            controls.apply(host, catalog.get(), page, command);
            controls.store(host);
        }
        true
    }

    fn permits_edit(&self, host: &dyn ClientSurfaceHost, key: &str) -> bool {
        notices::can_edit(host, key)
    }

    fn on_plugin_action_finished(
        &self,
        event: &ActionResult<'_>,
        host: &mut dyn ClientActionHost,
    ) {
        if event.plugin != NAME {
            return;
        }
        let mut controls: Controls = host.local_ui(NAME, KEY);
        if controls.finish(host, event) {
            controls.store(host);
        }
    }
}
